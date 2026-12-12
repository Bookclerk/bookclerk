//! GENERATED FILE - do not edit. Run `python3 scripts/gen-plugin-abi.py --write` after changing crates/bookclerk-plugin-abi/schema/plugin.capnp.
//!
//! Rust projection of the `rust-generated` section of `plugin.capnp`: owned
//! DTOs for every typed method payload plus `write_*` / `read_*` codecs over
//! the capnpc builders and readers. `$optional` scalars are `Option<T>`
//! (wire zero value = `None`); `{ ok, err }` reply unions are
//! `Result<T, PluginError>`.

#![allow(clippy::too_many_lines)]

use serde::{Deserialize, Serialize};

use crate::plugin_capnp;

/// Cap'n Proto list lengths are `u32`.
///
/// # Errors
///
/// Returns when `len` exceeds `u32::MAX`.
fn list_len(len: usize) -> capnp::Result<u32> {
    u32::try_from(len)
        .map_err(|_| capnp::Error::failed(format!("list length {len} exceeds UInt32")))
}

/// `$optional` text: empty means absent.
///
/// # Errors
///
/// Returns when the Cap'n Proto text is not valid UTF-8.
fn opt_text(t: capnp::text::Reader<'_>) -> capnp::Result<Option<String>> {
    let s = t.to_str()?;
    Ok(if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    })
}

/// `$optional` data: empty means absent.
fn opt_data(d: &[u8]) -> Option<Vec<u8>> {
    if d.is_empty() {
        None
    } else {
        Some(d.to_vec())
    }
}

/// `$optional` number: zero means absent.
fn opt_num<T: Default + PartialEq>(v: T) -> Option<T> {
    if v == T::default() {
        None
    } else {
        Some(v)
    }
}

/// Owned strings of a `List(Text)`.
///
/// # Errors
///
/// Returns when an element is not valid UTF-8.
fn read_text_list(list: capnp::text_list::Reader<'_>) -> capnp::Result<Vec<String>> {
    list.iter().map(|t| Ok(t?.to_string()?)).collect()
}

/// Named entrypoint a plugin exports (Cloudflare Workers named-entrypoint
/// analogue). Each value is a capability the host calls over RPC; triggers on
/// the default entrypoint (`event`, `job`) are declared separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Entrypoint {
    /// Storefront: login, scan, fetch, catalog search (`ContentSource`).
    #[default]
    Storefront,
    /// Object storage destination (`Destination`).
    Storage,
    /// Library database adapter (`Database`).
    DatabaseAdapter,
    /// Remote-library lifecycle: start/stop, scanLibrary, syncListening,
    /// pollEvents (`RemoteLibrary`).
    RemoteLibrary,
    /// Guest CLI (`PluginCli.describe` / `PluginCli.invoke`).
    Cli,
    /// OIDC bridge: relying-party client templates and `authenticateUser`.
    Oidc,
    /// Metadata provider: `lookup`, `search` and `chapters`
    /// (`MetadataProvider`).
    Metadata,
    /// Public media downloader: `downloadMedia` (`MediaDownloader`).
    MediaDownload,
    /// Metadata file dialects: `parse` and `render` (`MetadataFiles`).
    MetadataFiles,
    /// Notification delivery: `send` and `validateDestination` (`Notifier`).
    Notifier,
    /// Public address provider: `start`, `health` and `stop` (`Ingress`).
    Ingress,
    /// Model serving: `models` and `run` (`AiModels`).
    Ai,
    /// Guided setup: `provision` and `deprovision` (`Provisioning`).
    Provisioning,
    /// Observability destination: `logs`, `traces` and `metrics`
    /// (`ObservabilityDestination`).
    ObservabilityDestination,
}

impl Entrypoint {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Storefront => "storefront",
            Self::Storage => "storage",
            Self::DatabaseAdapter => "databaseAdapter",
            Self::RemoteLibrary => "remoteLibrary",
            Self::Cli => "cli",
            Self::Oidc => "oidc",
            Self::Metadata => "metadata",
            Self::MediaDownload => "mediaDownload",
            Self::MetadataFiles => "metadataFiles",
            Self::Notifier => "notifier",
            Self::Ingress => "ingress",
            Self::Ai => "ai",
            Self::Provisioning => "provisioning",
            Self::ObservabilityDestination => "observabilityDestination",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "storefront" => Some(Self::Storefront),
            "storage" => Some(Self::Storage),
            "databaseAdapter" => Some(Self::DatabaseAdapter),
            "remoteLibrary" => Some(Self::RemoteLibrary),
            "cli" => Some(Self::Cli),
            "oidc" => Some(Self::Oidc),
            "metadata" => Some(Self::Metadata),
            "mediaDownload" => Some(Self::MediaDownload),
            "metadataFiles" => Some(Self::MetadataFiles),
            "notifier" => Some(Self::Notifier),
            "ingress" => Some(Self::Ingress),
            "ai" => Some(Self::Ai),
            "provisioning" => Some(Self::Provisioning),
            "observabilityDestination" => Some(Self::ObservabilityDestination),
            _ => None,
        }
    }
}

impl From<Entrypoint> for plugin_capnp::Entrypoint {
    fn from(value: Entrypoint) -> Self {
        match value {
            Entrypoint::Storefront => Self::Storefront,
            Entrypoint::Storage => Self::Storage,
            Entrypoint::DatabaseAdapter => Self::DatabaseAdapter,
            Entrypoint::RemoteLibrary => Self::RemoteLibrary,
            Entrypoint::Cli => Self::Cli,
            Entrypoint::Oidc => Self::Oidc,
            Entrypoint::Metadata => Self::Metadata,
            Entrypoint::MediaDownload => Self::MediaDownload,
            Entrypoint::MetadataFiles => Self::MetadataFiles,
            Entrypoint::Notifier => Self::Notifier,
            Entrypoint::Ingress => Self::Ingress,
            Entrypoint::Ai => Self::Ai,
            Entrypoint::Provisioning => Self::Provisioning,
            Entrypoint::ObservabilityDestination => Self::ObservabilityDestination,
        }
    }
}

impl From<plugin_capnp::Entrypoint> for Entrypoint {
    fn from(value: plugin_capnp::Entrypoint) -> Self {
        match value {
            plugin_capnp::Entrypoint::Storefront => Self::Storefront,
            plugin_capnp::Entrypoint::Storage => Self::Storage,
            plugin_capnp::Entrypoint::DatabaseAdapter => Self::DatabaseAdapter,
            plugin_capnp::Entrypoint::RemoteLibrary => Self::RemoteLibrary,
            plugin_capnp::Entrypoint::Cli => Self::Cli,
            plugin_capnp::Entrypoint::Oidc => Self::Oidc,
            plugin_capnp::Entrypoint::Metadata => Self::Metadata,
            plugin_capnp::Entrypoint::MediaDownload => Self::MediaDownload,
            plugin_capnp::Entrypoint::MetadataFiles => Self::MetadataFiles,
            plugin_capnp::Entrypoint::Notifier => Self::Notifier,
            plugin_capnp::Entrypoint::Ingress => Self::Ingress,
            plugin_capnp::Entrypoint::Ai => Self::Ai,
            plugin_capnp::Entrypoint::Provisioning => Self::Provisioning,
            plugin_capnp::Entrypoint::ObservabilityDestination => Self::ObservabilityDestination,
        }
    }
}

/// Portal Accounts connect mode for storefronts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortalAuthMode {
    /// Guest did not declare a mode; the host assumes password login.
    #[default]
    Unspecified,
    /// Email / password login through the Accounts UI.
    Password,
    /// Browser sign-in through `loginStart`, `loginRequest` and
    /// `loginComplete`, served on the library's own origin (`SignInOffer`).
    Oauth,
    /// No sign-in at all: a catalog-only storefront, such as one that only
    /// serves feeds. The Accounts page offers it no card and the portal
    /// sign-in routes refuse it. An account stored before the plugin turned
    /// to `none` is still revoked when it is removed.
    None,
}

impl PortalAuthMode {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Password => "password",
            Self::Oauth => "oauth",
            Self::None => "none",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "password" => Some(Self::Password),
            "oauth" => Some(Self::Oauth),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

impl From<PortalAuthMode> for plugin_capnp::PortalAuthMode {
    fn from(value: PortalAuthMode) -> Self {
        match value {
            PortalAuthMode::Unspecified => Self::Unspecified,
            PortalAuthMode::Password => Self::Password,
            PortalAuthMode::Oauth => Self::Oauth,
            PortalAuthMode::None => Self::None,
        }
    }
}

impl From<plugin_capnp::PortalAuthMode> for PortalAuthMode {
    fn from(value: plugin_capnp::PortalAuthMode) -> Self {
        match value {
            plugin_capnp::PortalAuthMode::Unspecified => Self::Unspecified,
            plugin_capnp::PortalAuthMode::Password => Self::Password,
            plugin_capnp::PortalAuthMode::Oauth => Self::Oauth,
            plugin_capnp::PortalAuthMode::None => Self::None,
        }
    }
}

/// Value kind for a `CliArgSpec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CliArgKind {
    /// Free-form string argument (default).
    #[default]
    String,
    /// Boolean flag ("true" / "false").
    Bool,
    /// Integer argument.
    Int,
    /// Filesystem path argument.
    Path,
}

impl CliArgKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Path => "path",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "string" => Some(Self::String),
            "bool" => Some(Self::Bool),
            "int" => Some(Self::Int),
            "path" => Some(Self::Path),
            _ => None,
        }
    }
}

impl From<CliArgKind> for plugin_capnp::CliArgKind {
    fn from(value: CliArgKind) -> Self {
        match value {
            CliArgKind::String => Self::String,
            CliArgKind::Bool => Self::Bool,
            CliArgKind::Int => Self::Int,
            CliArgKind::Path => Self::Path,
        }
    }
}

impl From<plugin_capnp::CliArgKind> for CliArgKind {
    fn from(value: plugin_capnp::CliArgKind) -> Self {
        match value {
            plugin_capnp::CliArgKind::String => Self::String,
            plugin_capnp::CliArgKind::Bool => Self::Bool,
            plugin_capnp::CliArgKind::Int => Self::Int,
            plugin_capnp::CliArgKind::Path => Self::Path,
        }
    }
}

/// What family of creative work a record describes (FRBR work). Every record
/// names one: `unspecified` is refused by the host, so a guest that forgets
/// the field fails instead of silently describing a book. Whether a podcast
/// work is a show or an episode is structural, not a kind: an episode names
/// its show through `parentProductId`, a show names no parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkKind {
    /// Not set; the host refuses the record.
    #[default]
    Unspecified,
    /// A book: fiction or non-fiction, in any expression (read, narrated,
    /// dramatised, illustrated) and on any carrier.
    Book,
    /// A podcast: the show, or one episode of it when the record names a
    /// parent.
    Podcast,
}

impl WorkKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Book => "book",
            Self::Podcast => "podcast",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "book" => Some(Self::Book),
            "podcast" => Some(Self::Podcast),
            _ => None,
        }
    }
}

impl From<WorkKind> for plugin_capnp::WorkKind {
    fn from(value: WorkKind) -> Self {
        match value {
            WorkKind::Unspecified => Self::Unspecified,
            WorkKind::Book => Self::Book,
            WorkKind::Podcast => Self::Podcast,
        }
    }
}

impl From<plugin_capnp::WorkKind> for WorkKind {
    fn from(value: plugin_capnp::WorkKind) -> Self {
        match value {
            plugin_capnp::WorkKind::Unspecified => Self::Unspecified,
            plugin_capnp::WorkKind::Book => Self::Book,
            plugin_capnp::WorkKind::Podcast => Self::Podcast,
        }
    }
}

/// How a work is realised (FRBR expression): the kind of content you get,
/// independent of the carrier. A translation is not a kind: the expression's
/// language and its translator credits say it. `unspecified` is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExpressionKind {
    /// Not set; the host refuses the record.
    #[default]
    Unspecified,
    /// The written text, as sold in print and ebook editions.
    Text,
    /// A reading of the text by one or more narrators.
    Narration,
    /// A full-cast dramatisation or performance of the work.
    Dramatisation,
    /// Sequential art: comics, graphic novels, manga.
    Graphic,
    /// Audio that is itself the first realisation rather than a reading of a
    /// text: podcast episodes, lectures, single-voice originals.
    OriginalAudio,
}

impl ExpressionKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Text => "text",
            Self::Narration => "narration",
            Self::Dramatisation => "dramatisation",
            Self::Graphic => "graphic",
            Self::OriginalAudio => "originalAudio",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "text" => Some(Self::Text),
            "narration" => Some(Self::Narration),
            "dramatisation" => Some(Self::Dramatisation),
            "graphic" => Some(Self::Graphic),
            "originalAudio" => Some(Self::OriginalAudio),
            _ => None,
        }
    }
}

impl From<ExpressionKind> for plugin_capnp::ExpressionKind {
    fn from(value: ExpressionKind) -> Self {
        match value {
            ExpressionKind::Unspecified => Self::Unspecified,
            ExpressionKind::Text => Self::Text,
            ExpressionKind::Narration => Self::Narration,
            ExpressionKind::Dramatisation => Self::Dramatisation,
            ExpressionKind::Graphic => Self::Graphic,
            ExpressionKind::OriginalAudio => Self::OriginalAudio,
        }
    }
}

impl From<plugin_capnp::ExpressionKind> for ExpressionKind {
    fn from(value: plugin_capnp::ExpressionKind) -> Self {
        match value {
            plugin_capnp::ExpressionKind::Unspecified => Self::Unspecified,
            plugin_capnp::ExpressionKind::Text => Self::Text,
            plugin_capnp::ExpressionKind::Narration => Self::Narration,
            plugin_capnp::ExpressionKind::Dramatisation => Self::Dramatisation,
            plugin_capnp::ExpressionKind::Graphic => Self::Graphic,
            plugin_capnp::ExpressionKind::OriginalAudio => Self::OriginalAudio,
        }
    }
}

/// Carrier of an edition (FRBR manifestation): what form you receive.
/// Whether the host acquires an edition depends on the storefront's
/// `MediaSupport.fetches` and what the host supports, not on this value
/// alone. `unspecified` is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaKind {
    /// Not set; the host refuses the record.
    #[default]
    Unspecified,
    /// Downloadable audio: audiobooks and podcast episodes.
    Audio,
    /// A downloadable document: EPUB, PDF, CBZ and similar.
    Ebook,
    /// A printed edition.
    Print,
}

impl MediaKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Audio => "audio",
            Self::Ebook => "ebook",
            Self::Print => "print",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "audio" => Some(Self::Audio),
            "ebook" => Some(Self::Ebook),
            "print" => Some(Self::Print),
            _ => None,
        }
    }
}

impl From<MediaKind> for plugin_capnp::MediaKind {
    fn from(value: MediaKind) -> Self {
        match value {
            MediaKind::Unspecified => Self::Unspecified,
            MediaKind::Audio => Self::Audio,
            MediaKind::Ebook => Self::Ebook,
            MediaKind::Print => Self::Print,
        }
    }
}

impl From<plugin_capnp::MediaKind> for MediaKind {
    fn from(value: plugin_capnp::MediaKind) -> Self {
        match value {
            plugin_capnp::MediaKind::Unspecified => Self::Unspecified,
            plugin_capnp::MediaKind::Audio => Self::Audio,
            plugin_capnp::MediaKind::Ebook => Self::Ebook,
            plugin_capnp::MediaKind::Print => Self::Print,
        }
    }
}

/// Scheme of an external identifier. The scheme fixes whether the id names a
/// work or an edition, and whether it is strong (unique) or weak (shared).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdentifierScheme {
    /// ISBN-10 or ISBN-13 of an edition; weak, because one ISBN can sit on
    /// several editions. The host normalises it to ISBN-13.
    #[default]
    Isbn,
    /// Amazon ASIN of an edition in one marketplace; strong.
    Asin,
    /// OpenLibrary edition id (`OL…M`); strong.
    OpenLibraryEdition,
    /// OpenLibrary work id (`OL…W`); names the work, not an edition.
    OpenLibraryWork,
}

impl IdentifierScheme {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Isbn => "isbn",
            Self::Asin => "asin",
            Self::OpenLibraryEdition => "openLibraryEdition",
            Self::OpenLibraryWork => "openLibraryWork",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "isbn" => Some(Self::Isbn),
            "asin" => Some(Self::Asin),
            "openLibraryEdition" => Some(Self::OpenLibraryEdition),
            "openLibraryWork" => Some(Self::OpenLibraryWork),
            _ => None,
        }
    }
}

impl From<IdentifierScheme> for plugin_capnp::IdentifierScheme {
    fn from(value: IdentifierScheme) -> Self {
        match value {
            IdentifierScheme::Isbn => Self::Isbn,
            IdentifierScheme::Asin => Self::Asin,
            IdentifierScheme::OpenLibraryEdition => Self::OpenLibraryEdition,
            IdentifierScheme::OpenLibraryWork => Self::OpenLibraryWork,
        }
    }
}

impl From<plugin_capnp::IdentifierScheme> for IdentifierScheme {
    fn from(value: plugin_capnp::IdentifierScheme) -> Self {
        match value {
            plugin_capnp::IdentifierScheme::Isbn => Self::Isbn,
            plugin_capnp::IdentifierScheme::Asin => Self::Asin,
            plugin_capnp::IdentifierScheme::OpenLibraryEdition => Self::OpenLibraryEdition,
            plugin_capnp::IdentifierScheme::OpenLibraryWork => Self::OpenLibraryWork,
        }
    }
}

/// A contributor's responsibility for a work, expression or edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CreditRole {
    /// Wrote the work.
    #[default]
    Author,
    /// Reads the text in a narration.
    Narrator,
    /// Translated the text.
    Translator,
    /// Edited the work or the edition.
    Editor,
    /// Illustrated the work or the edition.
    Illustrator,
    /// Published the edition.
    Publisher,
    /// Hosts a podcast show or episode.
    Host,
    /// Performs a part in a dramatisation.
    Cast,
    /// Adapted the work into a dramatisation.
    Adaptor,
}

impl CreditRole {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Author => "author",
            Self::Narrator => "narrator",
            Self::Translator => "translator",
            Self::Editor => "editor",
            Self::Illustrator => "illustrator",
            Self::Publisher => "publisher",
            Self::Host => "host",
            Self::Cast => "cast",
            Self::Adaptor => "adaptor",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "author" => Some(Self::Author),
            "narrator" => Some(Self::Narrator),
            "translator" => Some(Self::Translator),
            "editor" => Some(Self::Editor),
            "illustrator" => Some(Self::Illustrator),
            "publisher" => Some(Self::Publisher),
            "host" => Some(Self::Host),
            "cast" => Some(Self::Cast),
            "adaptor" => Some(Self::Adaptor),
            _ => None,
        }
    }
}

impl From<CreditRole> for plugin_capnp::CreditRole {
    fn from(value: CreditRole) -> Self {
        match value {
            CreditRole::Author => Self::Author,
            CreditRole::Narrator => Self::Narrator,
            CreditRole::Translator => Self::Translator,
            CreditRole::Editor => Self::Editor,
            CreditRole::Illustrator => Self::Illustrator,
            CreditRole::Publisher => Self::Publisher,
            CreditRole::Host => Self::Host,
            CreditRole::Cast => Self::Cast,
            CreditRole::Adaptor => Self::Adaptor,
        }
    }
}

impl From<plugin_capnp::CreditRole> for CreditRole {
    fn from(value: plugin_capnp::CreditRole) -> Self {
        match value {
            plugin_capnp::CreditRole::Author => Self::Author,
            plugin_capnp::CreditRole::Narrator => Self::Narrator,
            plugin_capnp::CreditRole::Translator => Self::Translator,
            plugin_capnp::CreditRole::Editor => Self::Editor,
            plugin_capnp::CreditRole::Illustrator => Self::Illustrator,
            plugin_capnp::CreditRole::Publisher => Self::Publisher,
            plugin_capnp::CreditRole::Host => Self::Host,
            plugin_capnp::CreditRole::Cast => Self::Cast,
            plugin_capnp::CreditRole::Adaptor => Self::Adaptor,
        }
    }
}

/// Which level a credit attaches to. Ordinal 0 is the role's usual level, so
/// a guest sets this only when a credit departs from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CreditLevel {
    /// The role's usual level: author and adaptor on the work; narrator,
    /// translator, host and cast on the expression; editor, illustrator and
    /// publisher on the edition.
    #[default]
    RoleDefault,
    /// The work.
    Work,
    /// The expression.
    Expression,
    /// The edition.
    Edition,
}

impl CreditLevel {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::RoleDefault => "roleDefault",
            Self::Work => "work",
            Self::Expression => "expression",
            Self::Edition => "edition",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "roleDefault" => Some(Self::RoleDefault),
            "work" => Some(Self::Work),
            "expression" => Some(Self::Expression),
            "edition" => Some(Self::Edition),
            _ => None,
        }
    }
}

impl From<CreditLevel> for plugin_capnp::CreditLevel {
    fn from(value: CreditLevel) -> Self {
        match value {
            CreditLevel::RoleDefault => Self::RoleDefault,
            CreditLevel::Work => Self::Work,
            CreditLevel::Expression => Self::Expression,
            CreditLevel::Edition => Self::Edition,
        }
    }
}

impl From<plugin_capnp::CreditLevel> for CreditLevel {
    fn from(value: plugin_capnp::CreditLevel) -> Self {
        match value {
            plugin_capnp::CreditLevel::RoleDefault => Self::RoleDefault,
            plugin_capnp::CreditLevel::Work => Self::Work,
            plugin_capnp::CreditLevel::Expression => Self::Expression,
            plugin_capnp::CreditLevel::Edition => Self::Edition,
        }
    }
}

/// What one fetched file is to the edition it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchedFileRole {
    /// Not set; the host refuses a file without a role.
    #[default]
    Unspecified,
    /// One ordered piece of the edition (an audio part or chapter file, one
    /// volume of a set). The host joins parts in list order.
    Part,
    /// The whole edition in one file (an assembled M4B, an EPUB, a PDF).
    Whole,
    /// The edition's cover image.
    Cover,
    /// The store's own catalog record of the title, as JSON, when the host asked
    /// for it (`FetchOptions.saveMetadataJson`). The host stores it beside the
    /// audio as `<name>.metadata.json` and never parses it.
    CatalogRecord,
    /// The account's clips, notes and bookmarks for the title, as JSON, when the
    /// host asked for them (`FetchOptions.downloadClipsBookmarks`). The host
    /// stores it beside the audio as `<name>.clips.json` and never parses it.
    Annotations,
    /// A ZIP or tar archive of ordered parts, as the store hands it out. The
    /// host expands it in its confined media worker, under the fetch's byte
    /// budget, and the archive's audio entries, in entry-name order, become
    /// `part`s in its place (each titled by its file name without the
    /// extension). Other entries are dropped; an archive with no audio entry
    /// fails the fetch. Counts as a part: a reply may not also carry `whole`.
    Archive,
}

impl FetchedFileRole {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Part => "part",
            Self::Whole => "whole",
            Self::Cover => "cover",
            Self::CatalogRecord => "catalogRecord",
            Self::Annotations => "annotations",
            Self::Archive => "archive",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "part" => Some(Self::Part),
            "whole" => Some(Self::Whole),
            "cover" => Some(Self::Cover),
            "catalogRecord" => Some(Self::CatalogRecord),
            "annotations" => Some(Self::Annotations),
            "archive" => Some(Self::Archive),
            _ => None,
        }
    }
}

impl From<FetchedFileRole> for plugin_capnp::FetchedFileRole {
    fn from(value: FetchedFileRole) -> Self {
        match value {
            FetchedFileRole::Unspecified => Self::Unspecified,
            FetchedFileRole::Part => Self::Part,
            FetchedFileRole::Whole => Self::Whole,
            FetchedFileRole::Cover => Self::Cover,
            FetchedFileRole::CatalogRecord => Self::CatalogRecord,
            FetchedFileRole::Annotations => Self::Annotations,
            FetchedFileRole::Archive => Self::Archive,
        }
    }
}

impl From<plugin_capnp::FetchedFileRole> for FetchedFileRole {
    fn from(value: plugin_capnp::FetchedFileRole) -> Self {
        match value {
            plugin_capnp::FetchedFileRole::Unspecified => Self::Unspecified,
            plugin_capnp::FetchedFileRole::Part => Self::Part,
            plugin_capnp::FetchedFileRole::Whole => Self::Whole,
            plugin_capnp::FetchedFileRole::Cover => Self::Cover,
            plugin_capnp::FetchedFileRole::CatalogRecord => Self::CatalogRecord,
            plugin_capnp::FetchedFileRole::Annotations => Self::Annotations,
            plugin_capnp::FetchedFileRole::Archive => Self::Archive,
        }
    }
}

/// What a storefront's chapter markers mark (`PlainFetch.chapterKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChapterKind {
    /// The storefront does not say.
    #[default]
    Unknown,
    /// Literary chapters: what a listener would call the book's chapters.
    Chapters,
    /// Track or part boundaries: where the store cut its files, which need
    /// not fall on a chapter.
    Tracks,
}

impl ChapterKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Chapters => "chapters",
            Self::Tracks => "tracks",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unknown" => Some(Self::Unknown),
            "chapters" => Some(Self::Chapters),
            "tracks" => Some(Self::Tracks),
            _ => None,
        }
    }
}

impl From<ChapterKind> for plugin_capnp::ChapterKind {
    fn from(value: ChapterKind) -> Self {
        match value {
            ChapterKind::Unknown => Self::Unknown,
            ChapterKind::Chapters => Self::Chapters,
            ChapterKind::Tracks => Self::Tracks,
        }
    }
}

impl From<plugin_capnp::ChapterKind> for ChapterKind {
    fn from(value: plugin_capnp::ChapterKind) -> Self {
        match value {
            plugin_capnp::ChapterKind::Unknown => Self::Unknown,
            plugin_capnp::ChapterKind::Chapters => Self::Chapters,
            plugin_capnp::ChapterKind::Tracks => Self::Tracks,
        }
    }
}

/// Catalog search ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CatalogSort {
    /// Storefront relevance ranking (default).
    #[default]
    Relevance,
    /// Most popular first.
    Popularity,
    /// Highest rated first.
    Rating,
    /// Alphabetical by title.
    Title,
    /// Alphabetical by author.
    Author,
}

impl CatalogSort {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Popularity => "popularity",
            Self::Rating => "rating",
            Self::Title => "title",
            Self::Author => "author",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "relevance" => Some(Self::Relevance),
            "popularity" => Some(Self::Popularity),
            "rating" => Some(Self::Rating),
            "title" => Some(Self::Title),
            "author" => Some(Self::Author),
            _ => None,
        }
    }
}

impl From<CatalogSort> for plugin_capnp::CatalogSort {
    fn from(value: CatalogSort) -> Self {
        match value {
            CatalogSort::Relevance => Self::Relevance,
            CatalogSort::Popularity => Self::Popularity,
            CatalogSort::Rating => Self::Rating,
            CatalogSort::Title => Self::Title,
            CatalogSort::Author => Self::Author,
        }
    }
}

impl From<plugin_capnp::CatalogSort> for CatalogSort {
    fn from(value: plugin_capnp::CatalogSort) -> Self {
        match value {
            plugin_capnp::CatalogSort::Relevance => Self::Relevance,
            plugin_capnp::CatalogSort::Popularity => Self::Popularity,
            plugin_capnp::CatalogSort::Rating => Self::Rating,
            plugin_capnp::CatalogSort::Title => Self::Title,
            plugin_capnp::CatalogSort::Author => Self::Author,
        }
    }
}

/// Catalog search facet restricting which field the query matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CatalogField {
    /// Match any field.
    #[default]
    Any,
    /// Match author names.
    Author,
    /// Match narrator names.
    Narrator,
    /// Match series names.
    Series,
    /// Match genre / category labels.
    Genre,
}

impl CatalogField {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Author => "author",
            Self::Narrator => "narrator",
            Self::Series => "series",
            Self::Genre => "genre",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "any" => Some(Self::Any),
            "author" => Some(Self::Author),
            "narrator" => Some(Self::Narrator),
            "series" => Some(Self::Series),
            "genre" => Some(Self::Genre),
            _ => None,
        }
    }
}

impl From<CatalogField> for plugin_capnp::CatalogField {
    fn from(value: CatalogField) -> Self {
        match value {
            CatalogField::Any => Self::Any,
            CatalogField::Author => Self::Author,
            CatalogField::Narrator => Self::Narrator,
            CatalogField::Series => Self::Series,
            CatalogField::Genre => Self::Genre,
        }
    }
}

impl From<plugin_capnp::CatalogField> for CatalogField {
    fn from(value: plugin_capnp::CatalogField) -> Self {
        match value {
            plugin_capnp::CatalogField::Any => Self::Any,
            plugin_capnp::CatalogField::Author => Self::Author,
            plugin_capnp::CatalogField::Narrator => Self::Narrator,
            plugin_capnp::CatalogField::Series => Self::Series,
            plugin_capnp::CatalogField::Genre => Self::Genre,
        }
    }
}

/// How a purchase-hint query names the title to price.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PriceLookup {
    /// Any field may be used, strongest first (older hosts).
    #[default]
    Unspecified,
    /// `productId` names the store's own product; answer for it alone.
    Product,
    /// `isbn` names the edition; answer for that exact ISBN or not found.
    /// Sent only to a store that declared `CatalogCapabilities.priceByIsbn`.
    Isbn,
    /// `asin` names the edition; answer for that exact ASIN or not found.
    /// Sent only to a store that declared `CatalogCapabilities.priceByAsin`.
    Asin,
    /// Search by `title` and `authors`, and return every priced listing the
    /// search matched in `PurchaseHintResult.records`, so the host can place
    /// each one in the library model and keep only the recording it asked for.
    Title,
}

impl PriceLookup {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Product => "product",
            Self::Isbn => "isbn",
            Self::Asin => "asin",
            Self::Title => "title",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "product" => Some(Self::Product),
            "isbn" => Some(Self::Isbn),
            "asin" => Some(Self::Asin),
            "title" => Some(Self::Title),
            _ => None,
        }
    }
}

impl From<PriceLookup> for plugin_capnp::PriceLookup {
    fn from(value: PriceLookup) -> Self {
        match value {
            PriceLookup::Unspecified => Self::Unspecified,
            PriceLookup::Product => Self::Product,
            PriceLookup::Isbn => Self::Isbn,
            PriceLookup::Asin => Self::Asin,
            PriceLookup::Title => Self::Title,
        }
    }
}

impl From<plugin_capnp::PriceLookup> for PriceLookup {
    fn from(value: plugin_capnp::PriceLookup) -> Self {
        match value {
            plugin_capnp::PriceLookup::Unspecified => Self::Unspecified,
            plugin_capnp::PriceLookup::Product => Self::Product,
            plugin_capnp::PriceLookup::Isbn => Self::Isbn,
            plugin_capnp::PriceLookup::Asin => Self::Asin,
            plugin_capnp::PriceLookup::Title => Self::Title,
        }
    }
}

/// Whether an edition is abridged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Abridgement {
    /// The storefront did not say.
    #[default]
    Unknown,
    /// Unabridged edition.
    Unabridged,
    /// Abridged edition.
    Abridged,
}

impl Abridgement {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Unabridged => "unabridged",
            Self::Abridged => "abridged",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unknown" => Some(Self::Unknown),
            "unabridged" => Some(Self::Unabridged),
            "abridged" => Some(Self::Abridged),
            _ => None,
        }
    }
}

impl From<Abridgement> for plugin_capnp::Abridgement {
    fn from(value: Abridgement) -> Self {
        match value {
            Abridgement::Unknown => Self::Unknown,
            Abridgement::Unabridged => Self::Unabridged,
            Abridgement::Abridged => Self::Abridged,
        }
    }
}

impl From<plugin_capnp::Abridgement> for Abridgement {
    fn from(value: plugin_capnp::Abridgement) -> Self {
        match value {
            plugin_capnp::Abridgement::Unknown => Self::Unknown,
            plugin_capnp::Abridgement::Unabridged => Self::Unabridged,
            plugin_capnp::Abridgement::Abridged => Self::Abridged,
        }
    }
}

/// Whether an edition is marked as explicit (adult) content. A patron scope
/// can hide explicit editions; `unknown` and `clean` editions stay visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Explicitness {
    /// The storefront or file did not say.
    #[default]
    Unknown,
    /// Marked as not explicit.
    Clean,
    /// Marked as explicit (adult) content.
    Explicit,
}

impl Explicitness {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Clean => "clean",
            Self::Explicit => "explicit",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unknown" => Some(Self::Unknown),
            "clean" => Some(Self::Clean),
            "explicit" => Some(Self::Explicit),
            _ => None,
        }
    }
}

impl From<Explicitness> for plugin_capnp::Explicitness {
    fn from(value: Explicitness) -> Self {
        match value {
            Explicitness::Unknown => Self::Unknown,
            Explicitness::Clean => Self::Clean,
            Explicitness::Explicit => Self::Explicit,
        }
    }
}

impl From<plugin_capnp::Explicitness> for Explicitness {
    fn from(value: plugin_capnp::Explicitness) -> Self {
        match value {
            plugin_capnp::Explicitness::Unknown => Self::Unknown,
            plugin_capnp::Explicitness::Clean => Self::Clean,
            plugin_capnp::Explicitness::Explicit => Self::Explicit,
        }
    }
}

/// What kind of list a feed is, so the host can word and place its shelf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FeedKind {
    /// Not set; the host treats the feed as `editorial`.
    #[default]
    Unspecified,
    /// A sales chart: a bestseller list or a store's top sellers.
    Bestseller,
    /// Discounted or free books for a while.
    Deals,
    /// Books picked by editors, staff or critics.
    Editorial,
    /// Books that won or were shortlisted for an award.
    Award,
}

impl FeedKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Bestseller => "bestseller",
            Self::Deals => "deals",
            Self::Editorial => "editorial",
            Self::Award => "award",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unspecified" => Some(Self::Unspecified),
            "bestseller" => Some(Self::Bestseller),
            "deals" => Some(Self::Deals),
            "editorial" => Some(Self::Editorial),
            "award" => Some(Self::Award),
            _ => None,
        }
    }
}

impl From<FeedKind> for plugin_capnp::FeedKind {
    fn from(value: FeedKind) -> Self {
        match value {
            FeedKind::Unspecified => Self::Unspecified,
            FeedKind::Bestseller => Self::Bestseller,
            FeedKind::Deals => Self::Deals,
            FeedKind::Editorial => Self::Editorial,
            FeedKind::Award => Self::Award,
        }
    }
}

impl From<plugin_capnp::FeedKind> for FeedKind {
    fn from(value: plugin_capnp::FeedKind) -> Self {
        match value {
            plugin_capnp::FeedKind::Unspecified => Self::Unspecified,
            plugin_capnp::FeedKind::Bestseller => Self::Bestseller,
            plugin_capnp::FeedKind::Deals => Self::Deals,
            plugin_capnp::FeedKind::Editorial => Self::Editorial,
            plugin_capnp::FeedKind::Award => Self::Award,
        }
    }
}

/// Audio codec of a stream a store offers (`QualityOffer.codec`). Spelled as
/// the host's probed codecs are, so an offer compares with a held file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferedCodec {
    /// The store did not say; the host never upgrades to an unknown codec.
    #[default]
    Unknown,
    /// MPEG-4 AAC, lossy.
    Aac,
    /// Apple Lossless.
    Alac,
    /// FLAC, lossless.
    Flac,
    /// MPEG audio layer III (or I / II), lossy.
    Mp3,
    /// Opus, lossy.
    Opus,
    /// Vorbis, lossy.
    Vorbis,
    /// Dolby Digital Plus (E-AC-3), lossy.
    Eac3,
    /// Dolby AC-4, lossy.
    Ac4,
}

impl OfferedCodec {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Aac => "aac",
            Self::Alac => "alac",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Vorbis => "vorbis",
            Self::Eac3 => "eac3",
            Self::Ac4 => "ac4",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unknown" => Some(Self::Unknown),
            "aac" => Some(Self::Aac),
            "alac" => Some(Self::Alac),
            "flac" => Some(Self::Flac),
            "mp3" => Some(Self::Mp3),
            "opus" => Some(Self::Opus),
            "vorbis" => Some(Self::Vorbis),
            "eac3" => Some(Self::Eac3),
            "ac4" => Some(Self::Ac4),
            _ => None,
        }
    }
}

impl From<OfferedCodec> for plugin_capnp::OfferedCodec {
    fn from(value: OfferedCodec) -> Self {
        match value {
            OfferedCodec::Unknown => Self::Unknown,
            OfferedCodec::Aac => Self::Aac,
            OfferedCodec::Alac => Self::Alac,
            OfferedCodec::Flac => Self::Flac,
            OfferedCodec::Mp3 => Self::Mp3,
            OfferedCodec::Opus => Self::Opus,
            OfferedCodec::Vorbis => Self::Vorbis,
            OfferedCodec::Eac3 => Self::Eac3,
            OfferedCodec::Ac4 => Self::Ac4,
        }
    }
}

impl From<plugin_capnp::OfferedCodec> for OfferedCodec {
    fn from(value: plugin_capnp::OfferedCodec) -> Self {
        match value {
            plugin_capnp::OfferedCodec::Unknown => Self::Unknown,
            plugin_capnp::OfferedCodec::Aac => Self::Aac,
            plugin_capnp::OfferedCodec::Alac => Self::Alac,
            plugin_capnp::OfferedCodec::Flac => Self::Flac,
            plugin_capnp::OfferedCodec::Mp3 => Self::Mp3,
            plugin_capnp::OfferedCodec::Opus => Self::Opus,
            plugin_capnp::OfferedCodec::Vorbis => Self::Vorbis,
            plugin_capnp::OfferedCodec::Eac3 => Self::Eac3,
            plugin_capnp::OfferedCodec::Ac4 => Self::Ac4,
        }
    }
}

/// AAC profile of an offered AAC stream (`QualityOffer.aacProfile`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferedAacProfile {
    /// Not AAC, or the store did not say.
    #[default]
    Unknown,
    /// AAC-LC.
    Lc,
    /// HE-AAC (AAC-LC plus SBR).
    He,
    /// HE-AAC v2 (SBR plus parametric stereo).
    HeV2,
    /// xHE-AAC (USAC).
    Xhe,
}

impl OfferedAacProfile {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Lc => "lc",
            Self::He => "he",
            Self::HeV2 => "heV2",
            Self::Xhe => "xhe",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "unknown" => Some(Self::Unknown),
            "lc" => Some(Self::Lc),
            "he" => Some(Self::He),
            "heV2" => Some(Self::HeV2),
            "xhe" => Some(Self::Xhe),
            _ => None,
        }
    }
}

impl From<OfferedAacProfile> for plugin_capnp::OfferedAacProfile {
    fn from(value: OfferedAacProfile) -> Self {
        match value {
            OfferedAacProfile::Unknown => Self::Unknown,
            OfferedAacProfile::Lc => Self::Lc,
            OfferedAacProfile::He => Self::He,
            OfferedAacProfile::HeV2 => Self::HeV2,
            OfferedAacProfile::Xhe => Self::Xhe,
        }
    }
}

impl From<plugin_capnp::OfferedAacProfile> for OfferedAacProfile {
    fn from(value: plugin_capnp::OfferedAacProfile) -> Self {
        match value {
            plugin_capnp::OfferedAacProfile::Unknown => Self::Unknown,
            plugin_capnp::OfferedAacProfile::Lc => Self::Lc,
            plugin_capnp::OfferedAacProfile::He => Self::He,
            plugin_capnp::OfferedAacProfile::HeV2 => Self::HeV2,
            plugin_capnp::OfferedAacProfile::Xhe => Self::Xhe,
        }
    }
}

/// Why the host opens a plugin's entrypoints (`Invocation.purpose`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InvocationPurpose {
    /// Ordinary work: every required setting is set.
    #[default]
    Serve,
    /// Guided setup (`Entrypoints.provisioning`): settings may be incomplete.
    Provision,
}

impl InvocationPurpose {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Serve => "serve",
            Self::Provision => "provision",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "serve" => Some(Self::Serve),
            "provision" => Some(Self::Provision),
            _ => None,
        }
    }
}

impl From<InvocationPurpose> for plugin_capnp::InvocationPurpose {
    fn from(value: InvocationPurpose) -> Self {
        match value {
            InvocationPurpose::Serve => Self::Serve,
            InvocationPurpose::Provision => Self::Provision,
        }
    }
}

impl From<plugin_capnp::InvocationPurpose> for InvocationPurpose {
    fn from(value: plugin_capnp::InvocationPurpose) -> Self {
        match value {
            plugin_capnp::InvocationPurpose::Serve => Self::Serve,
            plugin_capnp::InvocationPurpose::Provision => Self::Provision,
        }
    }
}

/// The kind of public media `MediaDownloader.downloadMedia` downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteMedia {
    /// Cover art or another image.
    #[default]
    Image,
    /// A short audio sample of a book.
    Audio,
}

impl RemoteMedia {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "image" => Some(Self::Image),
            "audio" => Some(Self::Audio),
            _ => None,
        }
    }
}

impl From<RemoteMedia> for plugin_capnp::RemoteMedia {
    fn from(value: RemoteMedia) -> Self {
        match value {
            RemoteMedia::Image => Self::Image,
            RemoteMedia::Audio => Self::Audio,
        }
    }
}

impl From<plugin_capnp::RemoteMedia> for RemoteMedia {
    fn from(value: plugin_capnp::RemoteMedia) -> Self {
        match value {
            plugin_capnp::RemoteMedia::Image => Self::Image,
            plugin_capnp::RemoteMedia::Audio => Self::Audio,
        }
    }
}

/// A field of a `MetadataFileRecord`. Dialects declare in the manifest which
/// fields their format carries; a parsed record lists the ones its file
/// states, and a render request lists the ones to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetadataField {
    /// `MetadataFileRecord.title`.
    #[default]
    Title,
    /// `MetadataFileRecord.subtitle`.
    Subtitle,
    /// `MetadataFileRecord.description`.
    Description,
    /// `MetadataFileRecord.publisher`.
    Publisher,
    /// `MetadataFileRecord.publishedAt`.
    PublishedAt,
    /// `MetadataFileRecord.language`.
    Language,
    /// `MetadataFileRecord.genres`.
    Genres,
    /// `MetadataFileRecord.tags`.
    Tags,
    /// `MetadataFileRecord.abridgement`.
    Abridgement,
    /// `MetadataFileRecord.expressionKind`.
    ExpressionKind,
    /// `MetadataFileRecord.identifiers`.
    Identifiers,
    /// `MetadataFileRecord.credits` in the roles `creditRoles` names.
    Credits,
    /// `MetadataFileRecord.seriesEntries`.
    Series,
    /// `MetadataFileRecord.chapters`.
    Chapters,
    /// `MetadataFileRecord.durationMs`.
    Duration,
    /// `MetadataFileRecord.explicitness`.
    Explicitness,
}

impl MetadataField {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Subtitle => "subtitle",
            Self::Description => "description",
            Self::Publisher => "publisher",
            Self::PublishedAt => "publishedAt",
            Self::Language => "language",
            Self::Genres => "genres",
            Self::Tags => "tags",
            Self::Abridgement => "abridgement",
            Self::ExpressionKind => "expressionKind",
            Self::Identifiers => "identifiers",
            Self::Credits => "credits",
            Self::Series => "series",
            Self::Chapters => "chapters",
            Self::Duration => "duration",
            Self::Explicitness => "explicitness",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "title" => Some(Self::Title),
            "subtitle" => Some(Self::Subtitle),
            "description" => Some(Self::Description),
            "publisher" => Some(Self::Publisher),
            "publishedAt" => Some(Self::PublishedAt),
            "language" => Some(Self::Language),
            "genres" => Some(Self::Genres),
            "tags" => Some(Self::Tags),
            "abridgement" => Some(Self::Abridgement),
            "expressionKind" => Some(Self::ExpressionKind),
            "identifiers" => Some(Self::Identifiers),
            "credits" => Some(Self::Credits),
            "series" => Some(Self::Series),
            "chapters" => Some(Self::Chapters),
            "duration" => Some(Self::Duration),
            "explicitness" => Some(Self::Explicitness),
            _ => None,
        }
    }
}

impl From<MetadataField> for plugin_capnp::MetadataField {
    fn from(value: MetadataField) -> Self {
        match value {
            MetadataField::Title => Self::Title,
            MetadataField::Subtitle => Self::Subtitle,
            MetadataField::Description => Self::Description,
            MetadataField::Publisher => Self::Publisher,
            MetadataField::PublishedAt => Self::PublishedAt,
            MetadataField::Language => Self::Language,
            MetadataField::Genres => Self::Genres,
            MetadataField::Tags => Self::Tags,
            MetadataField::Abridgement => Self::Abridgement,
            MetadataField::ExpressionKind => Self::ExpressionKind,
            MetadataField::Identifiers => Self::Identifiers,
            MetadataField::Credits => Self::Credits,
            MetadataField::Series => Self::Series,
            MetadataField::Chapters => Self::Chapters,
            MetadataField::Duration => Self::Duration,
            MetadataField::Explicitness => Self::Explicitness,
        }
    }
}

impl From<plugin_capnp::MetadataField> for MetadataField {
    fn from(value: plugin_capnp::MetadataField) -> Self {
        match value {
            plugin_capnp::MetadataField::Title => Self::Title,
            plugin_capnp::MetadataField::Subtitle => Self::Subtitle,
            plugin_capnp::MetadataField::Description => Self::Description,
            plugin_capnp::MetadataField::Publisher => Self::Publisher,
            plugin_capnp::MetadataField::PublishedAt => Self::PublishedAt,
            plugin_capnp::MetadataField::Language => Self::Language,
            plugin_capnp::MetadataField::Genres => Self::Genres,
            plugin_capnp::MetadataField::Tags => Self::Tags,
            plugin_capnp::MetadataField::Abridgement => Self::Abridgement,
            plugin_capnp::MetadataField::ExpressionKind => Self::ExpressionKind,
            plugin_capnp::MetadataField::Identifiers => Self::Identifiers,
            plugin_capnp::MetadataField::Credits => Self::Credits,
            plugin_capnp::MetadataField::Series => Self::Series,
            plugin_capnp::MetadataField::Chapters => Self::Chapters,
            plugin_capnp::MetadataField::Duration => Self::Duration,
            plugin_capnp::MetadataField::Explicitness => Self::Explicitness,
        }
    }
}

/// How urgent a notification is. Routing rules carry a minimum severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationSeverity {
    /// Informational.
    #[default]
    Info,
    /// Needs attention soon.
    Warning,
    /// Needs attention now; ignores quiet hours for administrators.
    Critical,
}

impl NotificationSeverity {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }
}

impl From<NotificationSeverity> for plugin_capnp::NotificationSeverity {
    fn from(value: NotificationSeverity) -> Self {
        match value {
            NotificationSeverity::Info => Self::Info,
            NotificationSeverity::Warning => Self::Warning,
            NotificationSeverity::Critical => Self::Critical,
        }
    }
}

impl From<plugin_capnp::NotificationSeverity> for NotificationSeverity {
    fn from(value: plugin_capnp::NotificationSeverity) -> Self {
        match value {
            plugin_capnp::NotificationSeverity::Info => Self::Info,
            plugin_capnp::NotificationSeverity::Warning => Self::Warning,
            plugin_capnp::NotificationSeverity::Critical => Self::Critical,
        }
    }
}

/// Who a notification type is for. The account audience is reserved to the
/// host; a plugin may declare only operational and patron types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationAudience {
    /// Administrators and library channels.
    #[default]
    Operational,
    /// One patron, under their own preferences.
    Patron,
    /// Account mail and security notices; host-only.
    Account,
}

impl NotificationAudience {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Operational => "operational",
            Self::Patron => "patron",
            Self::Account => "account",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "operational" => Some(Self::Operational),
            "patron" => Some(Self::Patron),
            "account" => Some(Self::Account),
            _ => None,
        }
    }
}

impl From<NotificationAudience> for plugin_capnp::NotificationAudience {
    fn from(value: NotificationAudience) -> Self {
        match value {
            NotificationAudience::Operational => Self::Operational,
            NotificationAudience::Patron => Self::Patron,
            NotificationAudience::Account => Self::Account,
        }
    }
}

impl From<plugin_capnp::NotificationAudience> for NotificationAudience {
    fn from(value: plugin_capnp::NotificationAudience) -> Self {
        match value {
            plugin_capnp::NotificationAudience::Operational => Self::Operational,
            plugin_capnp::NotificationAudience::Patron => Self::Patron,
            plugin_capnp::NotificationAudience::Account => Self::Account,
        }
    }
}

/// Lifecycle step of an alert, for services such as PagerDuty that open and
/// close incidents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationAlertAction {
    /// Not an alert: a one-off message.
    #[default]
    None,
    /// Open (or update) the alert named by `alertKey`.
    Trigger,
    /// Close the alert named by `alertKey`.
    Resolve,
}

impl NotificationAlertAction {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Trigger => "trigger",
            Self::Resolve => "resolve",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "trigger" => Some(Self::Trigger),
            "resolve" => Some(Self::Resolve),
            _ => None,
        }
    }
}

impl From<NotificationAlertAction> for plugin_capnp::NotificationAlertAction {
    fn from(value: NotificationAlertAction) -> Self {
        match value {
            NotificationAlertAction::None => Self::None,
            NotificationAlertAction::Trigger => Self::Trigger,
            NotificationAlertAction::Resolve => Self::Resolve,
        }
    }
}

impl From<plugin_capnp::NotificationAlertAction> for NotificationAlertAction {
    fn from(value: plugin_capnp::NotificationAlertAction) -> Self {
        match value {
            plugin_capnp::NotificationAlertAction::None => Self::None,
            plugin_capnp::NotificationAlertAction::Trigger => Self::Trigger,
            plugin_capnp::NotificationAlertAction::Resolve => Self::Resolve,
        }
    }
}

/// Kind of destination a `Notifier` sends to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotifyDestinationKind {
    /// A library channel the instance itself is configured for (its settings
    /// hold the webhook or service key); `addressJson` is empty.
    #[default]
    Channel,
    /// One patron's own address on this instance (`addressJson`).
    Personal,
}

impl NotifyDestinationKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Channel => "channel",
            Self::Personal => "personal",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "channel" => Some(Self::Channel),
            "personal" => Some(Self::Personal),
            _ => None,
        }
    }
}

impl From<NotifyDestinationKind> for plugin_capnp::NotifyDestinationKind {
    fn from(value: NotifyDestinationKind) -> Self {
        match value {
            NotifyDestinationKind::Channel => Self::Channel,
            NotifyDestinationKind::Personal => Self::Personal,
        }
    }
}

impl From<plugin_capnp::NotifyDestinationKind> for NotifyDestinationKind {
    fn from(value: plugin_capnp::NotifyDestinationKind) -> Self {
        match value {
            plugin_capnp::NotifyDestinationKind::Channel => Self::Channel,
            plugin_capnp::NotifyDestinationKind::Personal => Self::Personal,
        }
    }
}

/// How one deliverability check or piece of advice came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotifyCheckOutcome {
    /// Passed; nothing to change.
    #[default]
    Passed,
    /// Works, but could be better.
    Warning,
    /// Likely to land in spam or be refused; fix it first.
    Failed,
    /// Not run: not set up, not approved, or the service did not answer.
    Skipped,
}

impl NotifyCheckOutcome {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Warning => "warning",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "passed" => Some(Self::Passed),
            "warning" => Some(Self::Warning),
            "failed" => Some(Self::Failed),
            "skipped" => Some(Self::Skipped),
            _ => None,
        }
    }
}

impl From<NotifyCheckOutcome> for plugin_capnp::NotifyCheckOutcome {
    fn from(value: NotifyCheckOutcome) -> Self {
        match value {
            NotifyCheckOutcome::Passed => Self::Passed,
            NotifyCheckOutcome::Warning => Self::Warning,
            NotifyCheckOutcome::Failed => Self::Failed,
            NotifyCheckOutcome::Skipped => Self::Skipped,
        }
    }
}

impl From<plugin_capnp::NotifyCheckOutcome> for NotifyCheckOutcome {
    fn from(value: plugin_capnp::NotifyCheckOutcome) -> Self {
        match value {
            plugin_capnp::NotifyCheckOutcome::Passed => Self::Passed,
            plugin_capnp::NotifyCheckOutcome::Warning => Self::Warning,
            plugin_capnp::NotifyCheckOutcome::Failed => Self::Failed,
            plugin_capnp::NotifyCheckOutcome::Skipped => Self::Skipped,
        }
    }
}

/// What a model does. A model has exactly one task, and the task fixes the
/// shape of `AiRunParams.input` and of the reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiTask {
    /// Turns each text into one vector; similar texts get nearby vectors.
    #[default]
    TextEmbeddings,
}

impl AiTask {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::TextEmbeddings => "textEmbeddings",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "textEmbeddings" => Some(Self::TextEmbeddings),
            _ => None,
        }
    }
}

impl From<AiTask> for plugin_capnp::AiTask {
    fn from(value: AiTask) -> Self {
        match value {
            AiTask::TextEmbeddings => Self::TextEmbeddings,
        }
    }
}

impl From<plugin_capnp::AiTask> for AiTask {
    fn from(value: plugin_capnp::AiTask) -> Self {
        match value {
            plugin_capnp::AiTask::TextEmbeddings => Self::TextEmbeddings,
        }
    }
}

/// What a text is to an embedding model. Some models embed a search query
/// differently from the documents it is matched against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiTextRole {
    /// Stored content: a description, a passage.
    #[default]
    Document,
    /// A search query matched against documents.
    Query,
}

impl AiTextRole {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Query => "query",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "document" => Some(Self::Document),
            "query" => Some(Self::Query),
            _ => None,
        }
    }
}

impl From<AiTextRole> for plugin_capnp::AiTextRole {
    fn from(value: AiTextRole) -> Self {
        match value {
            AiTextRole::Document => Self::Document,
            AiTextRole::Query => Self::Query,
        }
    }
}

impl From<plugin_capnp::AiTextRole> for AiTextRole {
    fn from(value: plugin_capnp::AiTextRole) -> Self {
        match value {
            plugin_capnp::AiTextRole::Document => Self::Document,
            plugin_capnp::AiTextRole::Query => Self::Query,
        }
    }
}

/// What kind of grant the operator gave a guided setup (`ProvisionGrant`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProvisionGrantKind {
    /// No grant: `deprovision` uses the instance's stored secrets.
    #[default]
    None,
    /// An API token the operator created at the provider and pasted.
    ApiToken,
    /// An OAuth access token from the provider's sign-in.
    OauthAccessToken,
}

impl ProvisionGrantKind {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ApiToken => "apiToken",
            Self::OauthAccessToken => "oauthAccessToken",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "apiToken" => Some(Self::ApiToken),
            "oauthAccessToken" => Some(Self::OauthAccessToken),
            _ => None,
        }
    }
}

impl From<ProvisionGrantKind> for plugin_capnp::ProvisionGrantKind {
    fn from(value: ProvisionGrantKind) -> Self {
        match value {
            ProvisionGrantKind::None => Self::None,
            ProvisionGrantKind::ApiToken => Self::ApiToken,
            ProvisionGrantKind::OauthAccessToken => Self::OauthAccessToken,
        }
    }
}

impl From<plugin_capnp::ProvisionGrantKind> for ProvisionGrantKind {
    fn from(value: plugin_capnp::ProvisionGrantKind) -> Self {
        match value {
            plugin_capnp::ProvisionGrantKind::None => Self::None,
            plugin_capnp::ProvisionGrantKind::ApiToken => Self::ApiToken,
            plugin_capnp::ProvisionGrantKind::OauthAccessToken => Self::OauthAccessToken,
        }
    }
}

/// One of the three observability signals, as Cloudflare Workers
/// Observability separates them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObservabilitySignal {
    /// Log records: invocation logs, custom logs and errors.
    #[default]
    Logs,
    /// Spans from automatic instrumentation.
    Traces,
    /// Metric data points: built-in metrics and custom metrics.
    Metrics,
}

impl ObservabilitySignal {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Traces => "traces",
            Self::Metrics => "metrics",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "logs" => Some(Self::Logs),
            "traces" => Some(Self::Traces),
            "metrics" => Some(Self::Metrics),
            _ => None,
        }
    }
}

impl From<ObservabilitySignal> for plugin_capnp::ObservabilitySignal {
    fn from(value: ObservabilitySignal) -> Self {
        match value {
            ObservabilitySignal::Logs => Self::Logs,
            ObservabilitySignal::Traces => Self::Traces,
            ObservabilitySignal::Metrics => Self::Metrics,
        }
    }
}

impl From<plugin_capnp::ObservabilitySignal> for ObservabilitySignal {
    fn from(value: plugin_capnp::ObservabilitySignal) -> Self {
        match value {
            plugin_capnp::ObservabilitySignal::Logs => Self::Logs,
            plugin_capnp::ObservabilitySignal::Traces => Self::Traces,
            plugin_capnp::ObservabilitySignal::Metrics => Self::Metrics,
        }
    }
}

/// How `ObservabilityBatch.body` is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObservabilityEncoding {
    /// OTLP/HTTP JSON (`application/json`), as Cloudflare destinations send.
    #[default]
    OtlpJson,
    /// OTLP/HTTP binary protobuf (`application/x-protobuf`).
    OtlpProtobuf,
}

impl ObservabilityEncoding {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::OtlpJson => "otlpJson",
            Self::OtlpProtobuf => "otlpProtobuf",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "otlpJson" => Some(Self::OtlpJson),
            "otlpProtobuf" => Some(Self::OtlpProtobuf),
            _ => None,
        }
    }
}

impl From<ObservabilityEncoding> for plugin_capnp::ObservabilityEncoding {
    fn from(value: ObservabilityEncoding) -> Self {
        match value {
            ObservabilityEncoding::OtlpJson => Self::OtlpJson,
            ObservabilityEncoding::OtlpProtobuf => Self::OtlpProtobuf,
        }
    }
}

impl From<plugin_capnp::ObservabilityEncoding> for ObservabilityEncoding {
    fn from(value: plugin_capnp::ObservabilityEncoding) -> Self {
        match value {
            plugin_capnp::ObservabilityEncoding::OtlpJson => Self::OtlpJson,
            plugin_capnp::ObservabilityEncoding::OtlpProtobuf => Self::OtlpProtobuf,
        }
    }
}

/// Aggregation temporality of the sums and histograms in a metrics batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetricsTemporality {
    /// Totals since the process started.
    #[default]
    Cumulative,
    /// Totals since the previous collection.
    Delta,
}

impl MetricsTemporality {
    /// Wire name of this enumerant (matches the TypeScript / Python SDK literal).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Cumulative => "cumulative",
            Self::Delta => "delta",
        }
    }

    /// Parse a wire name; `None` for unknown strings.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "cumulative" => Some(Self::Cumulative),
            "delta" => Some(Self::Delta),
            _ => None,
        }
    }
}

impl From<MetricsTemporality> for plugin_capnp::MetricsTemporality {
    fn from(value: MetricsTemporality) -> Self {
        match value {
            MetricsTemporality::Cumulative => Self::Cumulative,
            MetricsTemporality::Delta => Self::Delta,
        }
    }
}

impl From<plugin_capnp::MetricsTemporality> for MetricsTemporality {
    fn from(value: plugin_capnp::MetricsTemporality) -> Self {
        match value {
            plugin_capnp::MetricsTemporality::Cumulative => Self::Cumulative,
            plugin_capnp::MetricsTemporality::Delta => Self::Delta,
        }
    }
}

/// One declared event consumer: a `\[\[events.consumers\]\]` row the default
/// entrypoint's `event(batch)` handler accepts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventConsumerSpec {
    /// Versioned event type (snake_case, e.g. `book_acquired`).
    #[serde(default)]
    pub event_type: String,
    /// Schema versions the guest can consume; never empty.
    #[serde(default)]
    pub schema_versions: Vec<u32>,
    /// Whether `EventResult.suspended` is supported for this type.
    #[serde(default)]
    pub supports_suspend: bool,
}

/// Typed capability declaration returned by `describe()`. The host compares
/// it with `plugin.toml` and the operator grant; widening is rejected at spawn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCapabilities {
    /// Named entrypoints the guest exports.
    #[serde(default)]
    pub entrypoints: Vec<Entrypoint>,
    /// Event types the default entrypoint consumes (`event(batch)` trigger).
    #[serde(default)]
    pub consumes: Vec<EventConsumerSpec>,
    /// Event types the guest may publish through its `EVENTS` binding.
    #[serde(default)]
    pub produces: Vec<String>,
    /// Command types the default entrypoint runs (`job(controller)` trigger).
    #[serde(default)]
    pub jobs: Vec<String>,
    /// Plugin-owned database binding names (`\[\[databases\]\]`).
    #[serde(default)]
    pub databases: Vec<String>,
    /// Other named bindings the guest expects on `env` (`CONFIG`, `SECRETS`,
    /// `WORK_FS`, `OAUTH`, `KV`, `EVENTS`, `\[\[queues.producers\]\]` names, ...).
    #[serde(default)]
    pub bindings: Vec<String>,
    /// Queues the default entrypoint consumes (`queue(batch)` trigger).
    #[serde(default)]
    pub queue_consumers: Vec<String>,
    /// Queues the guest may send to through its `\[\[queues.producers\]\]` bindings.
    #[serde(default)]
    pub queue_producers: Vec<String>,
    /// Five-field UTC cron schedules the default entrypoint handles
    /// (`scheduled(controller)` trigger, `\[triggers\] crons`), normalized to
    /// single spaces.
    #[serde(default)]
    pub crons: Vec<String>,
    /// True when the guest declared `\[sockets\]`: it receives the host-brokered
    /// `Sockets` binding and may export a `SocketHandler` for pushed messages.
    #[serde(default)]
    pub sockets: bool,
    /// True when the guest declared `\[\[webhooks\]\]`: it receives the host-served
    /// `Webhooks` binding and may export a `WebhookHandler` the host wakes when
    /// it stores deliveries.
    #[serde(default)]
    pub webhooks: bool,
}

/// Catalog behaviours a storefront declares in `describe()`. Catalog search
/// reads them instead of special-casing plugin ids; every flag defaults to
/// false, so a guest that says nothing keeps the plain behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogCapabilities {
    /// True when `catalogDetail` resolves a bare ISBN (sent in both `productId`
    /// and `isbn`) to a full bibliographic record. Catalog search then asks this
    /// store to fill description, narrators, runtime and genres on lean result
    /// rows from any store that carry an ISBN.
    #[serde(default)]
    pub detail_by_isbn: bool,
    /// True when `purchaseHint` / `purchaseHints` price a query by its exact
    /// ISBN (`lookup = isbn`): the answer is the store's listing of that ISBN
    /// or not found, never a title match. The host then prices a card at this
    /// store by the ISBNs of the card's recording before searching by title.
    #[serde(default)]
    pub price_by_isbn: bool,
    /// True when `purchaseHint` / `purchaseHints` price a query by its exact
    /// ASIN (`lookup = asin`), as `priceByIsbn` does for ISBNs.
    #[serde(default)]
    pub price_by_asin: bool,
    /// True when `catalogDetail` resolves this store's own `productId` (an id
    /// its search, expand or deals hits gave) to a full bibliographic record.
    /// Catalog search then asks this store to fill lean result rows it listed
    /// itself, and title dialogs ask it for the editions it listed. A store
    /// that leaves it false is never woken for a detail lookup by product id.
    #[serde(default)]
    pub detail_by_product_id: bool,
    /// True when `qualityOffers` answers which audio quality an account would
    /// download for a title. The host's quality-upgrade check asks only stores
    /// that declare it.
    #[serde(default)]
    pub quality_offers: bool,
    /// True when `listSeries` answers the books of a series by the store's own
    /// series id. The host fills series from this store's ids only when set.
    #[serde(default)]
    pub series_listing: bool,
    /// True when `listContributor` answers the books of a contributor by the
    /// store's own contributor id. The host fills people from this store's ids
    /// only when set.
    #[serde(default)]
    pub contributor_listing: bool,
    /// True when `expandCandidates`, sent a seed that names only one of this
    /// store's own product ids (its `source` and `productId`, with no title,
    /// people or series), answers that product's related list as the store
    /// shows it ("listeners also enjoyed", "you might also like") and nothing
    /// else. The host's catalog fill asks only stores that declare it for the
    /// related lists of the books the library holds or wishes for.
    #[serde(default)]
    pub related_listing: bool,
    /// True when `listFeeds` and `readFeed` answer: the store offers ranked
    /// lists of books (bestsellers, deals, editors' picks) that the host shows
    /// as Discover shelves. The host asks only stores that declare it.
    #[serde(default)]
    pub feeds: bool,
}

/// Portal brand crossing the RPC boundary. Distinct from `plugin.toml`
/// `logo`: `iconUrl` is the live URL or data URI the SPA renders.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Brand {
    /// Brand id (often matches the plugin id); empty means "no brand".
    #[serde(default)]
    pub id: String,
    /// Display name shown next to the brand swatch.
    #[serde(default)]
    pub name: String,
    /// Background CSS color (hex or named).
    #[serde(default)]
    pub bg: String,
    /// Foreground CSS color for text on `bg`.
    #[serde(default)]
    pub fg: String,
    /// Accent CSS color for highlights / CTAs.
    #[serde(default)]
    pub accent: String,
    /// Icon URL or data URI for the portal.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

/// One discoverable config option group advertised for sources.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOption {
    /// Config key under the plugin's `config.toml` table.
    #[serde(default)]
    pub key: String,
    /// Operator-facing label for the option group.
    #[serde(default)]
    pub label: String,
    /// Allowed selectable values for this key.
    #[serde(default)]
    pub values: Vec<ConfigOptionValue>,
}

/// One selectable value under a `ConfigOption`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOptionValue {
    /// Value written to config when selected.
    #[serde(default)]
    pub id: String,
    /// Operator-facing label for this value.
    #[serde(default)]
    pub label: String,
}

/// Declared plugin CLI surface (`PluginCli.describe` / `describe().cli`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliSchema {
    /// Commands exposed as `bookclerk plugins <id> <command> ...`.
    #[serde(default)]
    pub commands: Vec<CliCommandSpec>,
}

/// One plugin CLI command under `CliSchema`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliCommandSpec {
    /// Command verb after the plugin id (for example "ping").
    #[serde(default)]
    pub name: String,
    /// Short help text for `--help`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Argument / flag specs for this command.
    #[serde(default)]
    pub args: Vec<CliArgSpec>,
}

/// One CLI argument or flag under a `CliCommandSpec`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliArgSpec {
    /// Internal arg name used as `CliArg.name` on invoke.
    #[serde(default)]
    pub name: String,
    /// Long flag without leading dashes (e.g. "message" -> `--message`).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long: Option<String>,
    /// Short flag character (e.g. "m" -> `-m`).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    /// Parsed value kind.
    #[serde(default)]
    pub kind: CliArgKind,
    /// When true, the host rejects invoke if the arg is missing.
    #[serde(default)]
    pub required: bool,
    /// Default string form when the operator omits the arg.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Help text for this arg.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// When true, the arg is positional rather than a flagged option.
    #[serde(default)]
    pub positional: bool,
}

/// One named argument value passed to `PluginCli.invoke`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliArg {
    /// Arg name matching a `CliArgSpec.name`.
    #[serde(default)]
    pub name: String,
    /// String form of the value (the guest parses per `CliArgSpec.kind`).
    #[serde(default)]
    pub value: String,
}

/// Params of `PluginCli.invoke`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliInvokeParams {
    /// Command name matching a `CliCommandSpec.name`.
    #[serde(default)]
    pub command: String,
    /// Named argument values.
    #[serde(default)]
    pub args: Vec<CliArg>,
}

/// Result of `PluginCli.invoke`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliInvokeResult {
    /// Process-style exit code (0 = success).
    #[serde(default)]
    pub exit_code: i32,
    /// Captured standard output text.
    #[serde(default)]
    pub stdout: String,
    /// Captured standard error text.
    #[serde(default)]
    pub stderr: String,
    /// Structured payload for machine consumers; empty `mediaType` when absent.
    #[serde(default)]
    pub payload: crate::ExtensibleConfig,
}

/// Author-facing database adapter configuration carried in
/// `DatabaseContext.adapter`. This is the generic bootstrap mechanism for
/// third-party adapters: the operator's granted `\[database.<id>\]` table plus
/// the scoped writable data dir. First-party host-managed adapters receive
/// host-private connect params in `DatabaseContext.config` instead.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseAdapterConfig {
    /// Scoped writable directory for this plugin (`.../plugins/<id>/data`).
    #[serde(default)]
    pub plugin_data_dir: String,
    /// Granted plugin settings (operator `\[database.<id>\]` table) as
    /// `application/json`; `{}` when the operator configured nothing.
    #[serde(default)]
    pub settings: crate::ExtensibleConfig,
    /// Named plugin database binding this open serves; empty for the primary
    /// library open. Adapters advertising `DbCapabilities.pluginDatabases` must
    /// serve each binding from its own isolated database.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    /// Host-issued opaque instance id for this (owner plugin, binding) pair.
    /// Collision-resistant and stable across re-opens. Empty for the primary
    /// library open. Third-party adapters must key isolated databases on this
    /// value rather than `binding` alone (two plugins may both declare `DB`).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// When true, open an existing binding unit and do not provision a missing
    /// one (read-only backup capture). False lets the adapter create the unit.
    #[serde(default)]
    pub open_existing: bool,
}

/// Operator-facing diagnostic lines printed by `bookclerk plugins diagnose`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnoseResult {
    /// Human-readable probe lines.
    #[serde(default)]
    pub lines: Vec<String>,
}

/// Source account metadata returned from login and stored by the host.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceAccount {
    /// Stable account id within this source plugin.
    #[serde(default)]
    pub account_id: String,
    /// Source plugin id (the host forces this to the guest's install id).
    #[serde(default)]
    pub source: String,
    /// Storefront marketplace / region code (for example `us`, `uk`).
    #[serde(default)]
    pub marketplace: String,
    /// Operator-facing label.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// When true, bare / scheduled scans include this account. Explicit CLI
    /// `--account` bypasses this flag.
    #[serde(default)]
    pub scan_enabled: bool,
}

/// Params of `ContentSource.login` and `ContentSource.loginStart`. Password
/// sources fill email/password; OAuth sources use callback / external fields.
/// There is no files-dir root or library DB path -- only `pluginDataDir`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginParams {
    /// Scoped writable directory for this plugin only (`.../plugins/<id>/data`).
    #[serde(default)]
    pub plugin_data_dir: String,
    /// Marketplace / locale for the storefront; empty means the guest default.
    #[serde(default)]
    pub marketplace: String,
    /// Operator label stored on the account row.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Account email / username for password logins; empty for pure OAuth.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Account password for password logins; never logged; empty for OAuth.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// When true, overwrite an existing sealed credential for this account.
    #[serde(default)]
    pub force: bool,
    /// Unused: hosts leave it empty since browser sign-in moved to `signIn`,
    /// and guests ignore it. Kept so the ordinals stay append-only.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_bind: Option<String>,
    /// Unused: hosts leave it empty since browser sign-in moved to `signIn`,
    /// and guests ignore it. Kept so the ordinals stay append-only.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_ipc: Option<String>,
    /// Unused: hosts leave it empty since browser sign-in moved to `signIn`,
    /// and guests ignore it. Kept so the ordinals stay append-only.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_public_base: Option<String>,
    /// When true, use external / paste-redirect OAuth instead of a local
    /// callback server.
    #[serde(default)]
    pub external: bool,
    /// Pre-supplied OAuth redirect URL (paste flow).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_url: Option<String>,
    /// Prefer QR output when the guest supports it.
    #[serde(default)]
    pub show_qr: bool,
    /// Seconds to wait for OAuth callback capture; guest default when 0.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Store-specific knobs as `application/json`; guests may ignore unknowns.
    #[serde(default)]
    pub extra: crate::ExtensibleConfig,
    /// Where the host serves this browser sign-in, on `loginStart` only. Its
    /// `path` is empty on `login`, and on a `loginStart` from a host that
    /// cannot serve one: the guest then fails with `unsupported` or falls back
    /// to `external`.
    #[serde(default)]
    pub sign_in: SignInOffer,
}

/// The host's offer for one browser sign-in (`LoginParams.signIn`).
///
/// The host serves `path` on the library's own origin, the one the person's
/// browser already reaches it at (a domain name, a local address, a branch,
/// the hosted demo), and forwards every request under it to the guest's
/// `ContentSource.loginRequest`. The guest needs no listener of its own. It
/// answers `loginStart` with a URL under `path` to serve its own pages (a
/// sign-in proxy), or with the provider's page when the provider redirects
/// back to `origin` + `path`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInOffer {
    /// Path prefix on the library's origin, such as
    /// `/api/portal/sign-in/3f9c...`: starts with `/`, no trailing slash, at
    /// most `maxSignInPathBytes`. Its last segment is a host-chosen token of
    /// 128 random bits, the only thing that admits a request, so the guest
    /// must not show it to anyone but the person signing in.
    #[serde(default)]
    pub path: String,
    /// The library's public origin (`https://books.example.com`), no path or
    /// trailing slash, when the operator pinned one; empty otherwise. A guest
    /// whose provider needs an absolute redirect URL refuses with
    /// `unsupported` when it is empty.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// One browser request under `SignInOffer.path`, for
/// `ContentSource.loginRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInRequest {
    /// Session id `loginStart` returned.
    #[serde(default)]
    pub session_id: String,
    /// Request method, an HTTP token (`GET`, `POST`, ...).
    #[serde(default)]
    pub method: String,
    /// Path and query in origin form, starting with `SignInOffer.path`, at
    /// most `maxSignInTargetBytes`.
    #[serde(default)]
    pub target: String,
    /// Request header fields in order, at most `maxSignInHeaders` and
    /// `maxSignInHeaderBytes`. The host removes `cookie`, `authorization`,
    /// `host`, hop-by-hop and forwarding fields: the library's own sign-in
    /// never reaches the guest.
    #[serde(default)]
    pub headers: Vec<OriginHeader>,
    /// Request body, at most `maxSignInRequestBodyBytes`; empty when none.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
}

/// The guest's answer to one `SignInRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInResponse {
    /// HTTP status code, 200 to 599 and never `101`.
    #[serde(default)]
    pub status: u16,
    /// Response header fields, at most `maxSignInHeaders` and
    /// `maxSignInHeaderBytes`. The host keeps only `content-type`, `location`
    /// (a path under `SignInOffer.path`, or an absolute `https://` URL) and
    /// `cache-control`, and sets its own security headers: the page runs in a
    /// sandbox with no access to the library's origin, and sets no cookies.
    #[serde(default)]
    pub headers: Vec<OriginHeader>,
    /// Response body, at most `maxSignInResponseBodyBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
}

/// Result of `ContentSource.login` / `loginComplete`: account metadata plus
/// opaque credentials for the host to seal into `encrypted_secrets`
/// (`provider = plugin id`). Guests never write secrets into the library DB.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResult {
    /// Account row fields for the host to upsert.
    #[serde(default)]
    pub account: SourceAccount,
    /// Opaque credential blob the host seals; empty when login only refreshed
    /// metadata. Guests choose the encoding (typically JSON bytes).
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub credentials: Option<Vec<u8>>,
}

/// Result of `ContentSource.loginStart` (interactive OAuth). The person
/// opens `url`; the host forwards each request under `LoginParams.signIn.path`
/// to `loginRequest` with `sessionId`, and `loginComplete` later uses it too.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginStartResult {
    /// Opaque session id for `loginRequest` and `loginComplete`.
    #[serde(default)]
    pub session_id: String,
    /// Browser URL the person should open: a path under
    /// `LoginParams.signIn.path` (the host serves it on the library's origin),
    /// or an absolute `https://` URL of the provider's own page.
    #[serde(default)]
    pub url: String,
}

/// Params of `ContentSource.loginComplete`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginCompleteParams {
    /// Session id previously returned by `loginStart`.
    #[serde(default)]
    pub session_id: String,
}

/// Host-sealed credentials for one account, delivered on `scan`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCredential {
    /// Account id the blob belongs to.
    #[serde(default)]
    pub account_id: String,
    /// Opaque credential bytes exactly as the guest returned them at login.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub credentials: Vec<u8>,
    /// True when another install keeps this account's sign-in (a branch keeps a
    /// `credentials = "single_keeper"` account for this library): use the
    /// access token as it is and never refresh it at the store. When it has
    /// expired, fail with `unauthorized` and `details.reason =
    /// "refresh_kept_elsewhere"`; the host then asks the keeper to refresh.
    #[serde(default)]
    pub refresh_kept_elsewhere: bool,
}

/// Params of `ContentSource.scan`: one page of one account's scan pass. The
/// host injects that account's sealed credentials so the plugin does not need a
/// private credential store under `pluginDataDir`, and drives the pass page by
/// page: the first call of a pass sends an empty `cursor`, every later call
/// echoes the previous page's `nextCursor`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanParams {
    /// Scoped plugin data directory.
    #[serde(default)]
    pub plugin_data_dir: String,
    /// Account this pass scans; always one of the plugin's connected accounts.
    #[serde(default)]
    pub account_id: String,
    /// Storefront page size; the host always sends an explicit value.
    #[serde(default)]
    pub page_size: u32,
    /// When true, import podcast/episode-style rows.
    #[serde(default)]
    pub import_episodes: bool,
    /// When true, import Plus/catalog entitlement titles.
    #[serde(default)]
    pub import_plus_titles: bool,
    /// Host-loaded credential blob for `accountId`.
    #[serde(default)]
    pub credential: AccountCredential,
    /// Opaque position the guest returned as `ScanPage.nextCursor`; empty on the
    /// first page of a pass. At most `maxScanCursorBytes`.
    #[serde(default)]
    pub cursor: String,
    /// Opaque token the guest returned as `ScanPage.syncToken` at the end of the
    /// account's last pass; empty asks for a full pass. At most
    /// `maxScanCursorBytes`.
    #[serde(default)]
    pub sync_token: String,
}

/// Media a plugin works with, declared in `describe()` and in the manifest's
/// `\[media\]` table. Required for plugins that export the storefront or
/// metadata entrypoint: the host refuses to spawn one whose `workKinds` or
/// `lists` is empty, holds `unspecified`, or is wider than its manifest, and
/// refuses any record whose kinds fall outside the declaration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSupport {
    /// Work kinds the plugin reports.
    #[serde(default)]
    pub work_kinds: Vec<WorkKind>,
    /// Edition carriers the plugin reports in scans, catalog search and
    /// metadata records.
    #[serde(default)]
    pub lists: Vec<MediaKind>,
    /// Edition carriers `ContentSource.fetchTitle` can deliver; a subset of
    /// `lists`. Empty for metadata providers and for stores that only list.
    #[serde(default)]
    pub fetches: Vec<MediaKind>,
}

/// One external identifier a storefront or metadata provider reports.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identifier {
    /// Scheme the value belongs to; it decides the identifier's level.
    #[serde(default)]
    pub scheme: IdentifierScheme,
    /// The identifier as the source printed it; the host trims and normalises.
    #[serde(default)]
    pub value: String,
    /// Marketplace the id is scoped to (ASIN); absent for global schemes.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marketplace: Option<String>,
}

/// One credited contributor. Credits are listed in billing order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credit {
    /// Contributor display name as the source prints it, one person or body.
    #[serde(default)]
    pub name: String,
    /// What the contributor did.
    #[serde(default)]
    pub role: CreditRole,
    /// Level the credit attaches to.
    #[serde(default)]
    pub level: CreditLevel,
    /// The store's own id for this contributor (an Audible author ASIN) when
    /// it has one. Two credits with one store id are one person to the host;
    /// a name alone never joins two people (docs/adr/entity-identity.md).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_contributor_id: Option<String>,
}

/// One piece of a genre label path, as the source names it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreLabelPiece {
    /// The piece's display text as the source prints it ("Epic", "Fantasy",
    /// "FIC009000"). Never translated or mapped by the plugin.
    #[serde(default)]
    pub name: String,
    /// The source's own id for this node when it has one (an Audible category
    /// id, a Thema or BISAC code an ONIX feed carried).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
}

/// One genre label as the source gives it. A store with a category tree sends
/// the whole ladder, broadest first ("Science Fiction & Fantasy" > "Fantasy" >
/// "Epic"); a flat tag is a one-piece path. Plugins split combined strings
/// into labels but never map them: the host matches every label to the
/// library's genre vocabulary (docs/adr/genre-vocabulary.md).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreLabel {
    /// The path's pieces, broadest first; never empty.
    #[serde(default)]
    pub path: Vec<GenreLabelPiece>,
}

/// A work's place in one series.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesEntry {
    /// Series name as the source prints it.
    #[serde(default)]
    pub name: String,
    /// Position label as the source prints it (`1`, `2.5`, `1-3`).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    /// The store's own id for the series (an Audible series ASIN) when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_series_id: Option<String>,
}

/// One library title returned by `ContentSource.scan`. The host forces `source`
/// to the plugin id and, until the library stores works, expressions and
/// editions, maps the record onto one flat library row.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanBook {
    /// Account that owns this library entry.
    #[serde(default)]
    pub account_id: String,
    /// Storefront product / SKU id.
    #[serde(default)]
    pub product_id: String,
    /// Primary title string.
    #[serde(default)]
    pub title: String,
    /// Marketplace / region when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marketplace: Option<String>,
    /// Publisher name when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Runtime in whole minutes when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_minutes: Option<i64>,
    /// Subtitle when distinct from `title`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Kind of work the title is.
    #[serde(default)]
    pub work_kind: WorkKind,
    /// How the work is realised in this edition.
    #[serde(default)]
    pub expression_kind: ExpressionKind,
    /// Carrier of this edition.
    #[serde(default)]
    pub media_kind: MediaKind,
    /// External identifiers (ISBN, ASIN, OpenLibrary ids).
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Credited contributors in billing order.
    #[serde(default)]
    pub credits: Vec<Credit>,
    /// Series the work belongs to.
    #[serde(default)]
    pub series_entries: Vec<SeriesEntry>,
    /// Product id of the parent podcast show, for a podcast episode.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_product_id: Option<String>,
    /// Content language code when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Whether the edition is abridged when the storefront says so.
    #[serde(default)]
    pub abridgement: Abridgement,
    /// Publication date as RFC 3339 when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// When the account bought or added the title, as RFC 3339, when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchased_at: Option<String>,
    /// Genre labels as the source gives them, ladders whole.
    #[serde(default)]
    pub genres: Vec<GenreLabel>,
    /// Whether the storefront marks the edition explicit (adult) content.
    #[serde(default)]
    pub explicitness: Explicitness,
}

/// One page of an account's scan pass, the result of `ContentSource.scan`.
/// A pass is the run of pages from an empty `cursor` to the page whose
/// `nextCursor` is empty; `syncToken` and `complete` are read from that last
/// page only. A guest that does not page answers the first call with every
/// title, an empty `nextCursor` and `complete = true`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPage {
    /// Titles for the host to upsert; at most `maxScanPageBooks`.
    #[serde(default)]
    pub books: Vec<ScanBook>,
    /// Product ids the storefront reports as gone from the account since the
    /// pass's `syncToken` (delta passes only); at most `maxScanPageBooks`.
    #[serde(default)]
    pub removed: Vec<String>,
    /// Opaque position of the next page; empty ends the pass. At most
    /// `maxScanCursorBytes`; never equal to the cursor this page answered.
    #[serde(default)]
    pub next_cursor: String,
    /// On the last page: the opaque token the host sends as
    /// `ScanParams.syncToken` on the account's next pass; empty means the next
    /// pass is a full one. At most `maxScanCursorBytes`.
    #[serde(default)]
    pub sync_token: String,
    /// On the last page: true when the pass listed every title the account
    /// holds (a full pass), false for a delta pass that listed only changes.
    #[serde(default)]
    pub complete: bool,
    /// Storefront requests this page took.
    #[serde(default)]
    pub store_pages: u32,
    /// The account's credentials as the guest holds them after refreshing them
    /// while producing this page (for example a renewed access token): the
    /// same encoding login returned, a JSON object of at most
    /// `maxRefreshedCredentialBytes`. The host stores them in place of the
    /// credentials it sent, unless the account was signed in again meanwhile,
    /// and sends them on the pass's later pages. Empty when nothing changed.
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub refreshed_credentials: Option<Vec<u8>>,
}

/// Fetch-relevant acquire knobs the host forwards so external load matches
/// in-process. Packaging / naming knobs stay host-side.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchOptions {
    /// Prefer Widevine/CENC download when the store offers it.
    #[serde(default)]
    pub widevine: bool,
    /// Prefer xHE-AAC on the Widevine path when offered.
    #[serde(default)]
    pub xhe_aac: bool,
    /// Local Widevine `.wvd` path granted to the guest.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widevine_cdm_path: Option<String>,
    /// Remote L3 CDM provider URL; empty means the classic default, `off`
    /// disables remote provisioning.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widevine_cdm_provider: Option<String>,
    /// When true, download a cover image alongside audio.
    #[serde(default)]
    pub download_cover: bool,
    /// When true, download a companion PDF when the store exposes one.
    #[serde(default)]
    pub download_pdf: bool,
    /// Cover image size request (`500`, `1215`, or `native`).
    #[serde(default)]
    pub cover_size: String,
    /// Preferred chapter API layout when fetching (`tree` or `flat`).
    #[serde(default)]
    pub chapter_layout: String,
    /// When true, trim Audible brand intro/outro from the remux window.
    #[serde(default)]
    pub strip_audible_brand_audio: bool,
    /// When true, hand back the account's clips and bookmarks for the title as
    /// an `annotations` file when the store keeps them.
    #[serde(default)]
    pub download_clips_bookmarks: bool,
    /// Retired: hosts always send false and guests ignore it. A kept encrypted
    /// download plays only with its keys, which the host does not store.
    #[serde(default)]
    pub retain_aax_file: bool,
    /// Fetch speed cap in KB/s (`0` = unlimited).
    #[serde(default)]
    pub download_speed_limit_kbps: u32,
    /// When true, hand back the store's catalog record of the title as a
    /// `catalogRecord` file.
    #[serde(default)]
    pub save_metadata_json: bool,
}

/// Params of `ContentSource.fetchTitle`. The plugin answers with plain
/// (DRM-free) streams, which the host drains into its own work folder. The
/// host injects credentials; guests must not open `library.db` or
/// `master.key`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchTitleParams {
    /// Scoped plugin data directory.
    #[serde(default)]
    pub plugin_data_dir: String,
    /// Account whose credentials apply.
    #[serde(default)]
    pub account_id: String,
    /// Library / storefront title id to download.
    #[serde(default)]
    pub title_id: String,
    /// Host-loaded credential blob for this account; empty when unavailable.
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub credentials: Option<Vec<u8>>,
    /// Granted `\[sources.<id>\]` table as `application/json`.
    #[serde(default)]
    pub source_config: crate::ExtensibleConfig,
    /// Fetch-relevant acquire options.
    #[serde(default)]
    pub fetch: FetchOptions,
    /// As `AccountCredential.refreshKeptElsewhere`, for `credentials`.
    #[serde(default)]
    pub refresh_kept_elsewhere: bool,
    /// Bytes the host already holds from an earlier attempt at this title, per
    /// file key. Empty on a fresh start. The guest may begin those files'
    /// bodies at the given offsets (`FetchedStream.startOffset`).
    #[serde(default)]
    pub resume: Vec<FetchResume>,
}

/// How far an earlier attempt got with one file (`FetchTitleParams.resume`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResume {
    /// The file's `FetchedStream.key` from the earlier attempt.
    #[serde(default)]
    pub key: String,
    /// Bytes of the file the host holds, from the start of the file.
    #[serde(default)]
    pub offset: u64,
    /// The earlier attempt's `FetchedStream.validator`, echoed; empty when it
    /// had none. A guest whose current validator differs restarts the file.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator: Option<String>,
}

/// One chapter marker of a fetched title.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterMarker {
    /// Chapter title.
    #[serde(default)]
    pub title: String,
    /// Chapter start offset in milliseconds from the beginning of the title.
    #[serde(default)]
    pub start_ms: u64,
}

/// Success payload of `ContentSource.listAccounts`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceAccounts {
    /// Accounts the guest knows about.
    #[serde(default)]
    pub accounts: Vec<SourceAccount>,
}

/// Params of `ContentSource.searchCatalog`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCatalogParams {
    /// Free-text search query.
    #[serde(default)]
    pub query: String,
    /// Storefront region / marketplace code; empty means the guest default.
    #[serde(default)]
    pub region: String,
    /// Maximum hits to return; 0 means the storefront default (20 hits).
    #[serde(default)]
    pub limit: u32,
    /// 1-based page for storefronts that page.
    #[serde(default)]
    pub page: u32,
    /// Sort order.
    #[serde(default)]
    pub sort: CatalogSort,
    /// Facet restriction.
    #[serde(default)]
    pub field: CatalogField,
    /// Preferred content language (soft-prioritize; e.g. `en`).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// Params of `ContentSource.expandCandidates`. Seed fields identify a known
/// title; the guest returns related catalog hits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpandCandidatesParams {
    /// Source plugin id hint when expanding across storefronts.
    #[serde(default)]
    pub source: String,
    /// Seed storefront product id.
    #[serde(default)]
    pub product_id: String,
    /// Seed title text.
    #[serde(default)]
    pub title: String,
    /// Seed authors string.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    /// Seed narrators string.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrators: Option<String>,
    /// Seed series name.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// Seed series ASIN when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_asin: Option<String>,
    /// Seed Amazon ASIN.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    /// Seed ISBN.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    /// Storefront region / marketplace code.
    #[serde(default)]
    pub region: String,
    /// Maximum candidates to return; the host always sends an explicit value.
    #[serde(default)]
    pub limit: u32,
}

/// Params of `ContentSource.purchaseHint`. At least one identity field
/// (`productId` / `asin` / `isbn` / title+authors) should be set; guests may
/// return `invalid_params` when none are usable.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseHintParams {
    /// Storefront product id when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// Title text for fuzzy lookup.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Authors string for fuzzy lookup.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    /// Amazon ASIN when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    /// ISBN when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    /// Storefront region / marketplace code.
    #[serde(default)]
    pub region: String,
    /// When true, guests should include live price fields when available.
    #[serde(default)]
    pub with_price: bool,
    /// How the host asks the store to find the title. `unspecified` (an older
    /// host) leaves the guest free to use any field, as before.
    #[serde(default)]
    pub lookup: PriceLookup,
}

/// Params of `ContentSource.listDeals`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListDealsParams {
    /// Maximum number of deals to return; guest default when 0.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Params of `ContentSource.catalogDetail`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDetailParams {
    /// Store product id (Libro ISBN or ISBN-slug).
    #[serde(default)]
    pub product_id: String,
    /// ISBN when it differs from `productId`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
}

/// Params of `ContentSource.revokeAccount`. The host sends the credentials it
/// is about to delete so the guest can sign the device out at the store.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeAccountParams {
    /// Account being revoked.
    #[serde(default)]
    pub account_id: String,
    /// Decrypted credential blob for this account, exactly as login returned
    /// it; never log it. Empty when none is stored.
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub credentials: Option<Vec<u8>>,
}

/// One catalog / candidate hit returned by `searchCatalog`,
/// `expandCandidates`, `listDeals`, and `catalogDetail`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogHit {
    /// Storefront product / SKU id.
    #[serde(default)]
    pub product_id: String,
    /// Primary title.
    #[serde(default)]
    pub title: String,
    /// Storefront product page URL.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Cover image URL.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// Hit origin label (plugin id or storefront name).
    #[serde(default)]
    pub origin: String,
    /// Subtitle when distinct from `title`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Long description / blurb when fetched.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Publisher name when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Runtime in whole minutes.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_minutes: Option<i64>,
    /// Publication date string as provided by the storefront.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Genre labels as the source gives them, ladders whole.
    #[serde(default)]
    pub genres: Vec<GenreLabel>,
    /// Content language code when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Current price in minor units (cents).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_cents: Option<i64>,
    /// ISO currency code for `priceCents`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// Pre-formatted price for display.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_label: Option<String>,
    /// Aggregate rating when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_overall: Option<f64>,
    /// Number of ratings when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_count: Option<i64>,
    /// Whether the edition is abridged when the storefront says so.
    #[serde(default)]
    pub abridgement: Abridgement,
    /// Kind of work the hit is.
    #[serde(default)]
    pub work_kind: WorkKind,
    /// How the work is realised in this edition.
    #[serde(default)]
    pub expression_kind: ExpressionKind,
    /// Carrier of this edition.
    #[serde(default)]
    pub media_kind: MediaKind,
    /// External identifiers (ISBN, ASIN, OpenLibrary ids).
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Credited contributors in billing order.
    #[serde(default)]
    pub credits: Vec<Credit>,
    /// Series the work belongs to.
    #[serde(default)]
    pub series_entries: Vec<SeriesEntry>,
    /// Product id of the parent podcast show, for a podcast episode.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_product_id: Option<String>,
    /// The storefront's own rank for this hit in `searchCatalog` results:
    /// 1-based position in the store's ordering for the requested sort across
    /// all pages (page 2 of 20-hit pages starts at 21), or a store-wide
    /// popularity rank when the store has one. 0 means unranked. Catalog search
    /// merges stores by it for relevance and popularity sorts and puts unranked
    /// hits after ranked ones. Other catalog methods leave it 0.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_hint: Option<u32>,
    /// Whether the storefront marks the edition explicit (adult) content.
    #[serde(default)]
    pub explicitness: Explicitness,
    /// Absolute `https://` URL of a short audio sample of this edition that
    /// the storefront offers publicly (a few minutes, in any format the media
    /// worker decodes). The host never hands it to a client: a book's details
    /// play it through a same-origin path, fetched by a `mediaDownload` plugin with
    /// `media = audio` and re-encoded in the media worker. Empty when the store
    /// has none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_url: Option<String>,
}

/// Success payload of the catalog list methods.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogHits {
    /// Hits in storefront order.
    #[serde(default)]
    pub hits: Vec<CatalogHit>,
}

/// Success payload of `ContentSource.catalogDetail`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDetail {
    /// False when the product is unknown to the storefront (`hit` is empty).
    #[serde(default)]
    pub found: bool,
    /// Full catalog record when `found`.
    #[serde(default)]
    pub hit: CatalogHit,
}

/// Params of `ContentSource.listSeries`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSeriesParams {
    /// The store's own id for the series, as its `SeriesEntry.storeSeriesId`
    /// gave it; never empty.
    #[serde(default)]
    pub store_series_id: String,
    /// The series name the host knows it by; a hint only.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Storefront region / marketplace code.
    #[serde(default)]
    pub region: String,
    /// 1-based page; 0 means the first.
    #[serde(default)]
    pub page: u32,
    /// Maximum books per page; 0 means the storefront default.
    #[serde(default)]
    pub limit: u32,
}

/// Params of `ContentSource.listContributor`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListContributorParams {
    /// The store's own id for the contributor, as its
    /// `Credit.storeContributorId` gave it; never empty.
    #[serde(default)]
    pub store_contributor_id: String,
    /// The name the host knows the contributor by; a hint only.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The role the host is filling (an author's or a narrator's books); a hint
    /// for stores that list them apart.
    #[serde(default)]
    pub role: CreditRole,
    /// Storefront region / marketplace code.
    #[serde(default)]
    pub region: String,
    /// 1-based page; 0 means the first.
    #[serde(default)]
    pub page: u32,
    /// Maximum books per page; 0 means the storefront default.
    #[serde(default)]
    pub limit: u32,
}

/// What a store says about a series or contributor itself.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityProfile {
    /// The name as the store prints it.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The store's description of a series, or biography of a person.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Absolute `https://` URL of the series' artwork or the person's photo.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    /// The store's page for the series or person.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Success payload of `listSeries` and `listContributor`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityListing {
    /// False when the store does not know the id (`hits` is empty).
    #[serde(default)]
    pub found: bool,
    /// The store's text for the series or person.
    #[serde(default)]
    pub profile: EntityProfile,
    /// One page of the entity's books, in the store's order (series order for a
    /// series). Each hit carries its credits and series entries, so the host
    /// places it in the series or under the person.
    #[serde(default)]
    pub hits: Vec<CatalogHit>,
    /// The next page to ask for; 0 when this is the last.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
    /// How many books the store lists for the entity, when it says.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
}

/// Who publishes a feed's list, as its shelf credits it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedAttribution {
    /// The credit line shown under the shelf heading ("Data from ...") as its
    /// subtitle.
    #[serde(default)]
    pub label: String,
    /// Absolute `https://` URL of the list's own page: a host name (no IP
    /// address, so the last label is not a number), an optional port up to
    /// 65535, no user info. The host stores it with the feed; Discover does
    /// not link it yet.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// One feed a storefront offers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedDescriptor {
    /// The store's stable id for the feed, unique within the plugin (for
    /// example `hardcover-fiction`); the host keys the shelf by it. Never empty.
    #[serde(default)]
    pub feed_id: String,
    /// Shelf heading, as readers know the list.
    #[serde(default)]
    pub title: String,
    /// One-line description of the list. The host stores it; a feed shelf's
    /// subtitle is the attribution label for now.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// What kind of list it is.
    #[serde(default)]
    pub kind: FeedKind,
    /// Region / marketplace codes the feed is published for (`us`, `de`, ...);
    /// empty when it is not regional.
    #[serde(default)]
    pub regions: Vec<String>,
    /// Content language codes the list's books are mostly in; empty when mixed
    /// or unknown.
    #[serde(default)]
    pub languages: Vec<String>,
    /// How often the list changes, in hours: the host reuses its last answer
    /// for this long before reading the list again. The host honours 24 to
    /// 720 hours: shorter is read as 24 (never more often than daily), longer
    /// as 720 (30 days). Absent or 0 means 24.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_every_hours: Option<u32>,
    /// The credit the shelf shows.
    #[serde(default)]
    pub attribution: FeedAttribution,
    /// Carriers the list's entries are (print, ebook, audio). For now the host
    /// shows only audio entries and skips print and ebook ones; matching them
    /// to works across formats comes later.
    #[serde(default)]
    pub media_kinds: Vec<MediaKind>,
}

/// Success payload of `listFeeds`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedList {
    /// Feeds in the order the store suggests showing them.
    #[serde(default)]
    pub feeds: Vec<FeedDescriptor>,
}

/// Params of `ContentSource.readFeed`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadFeedParams {
    /// A `FeedDescriptor.feedId` from `listFeeds`; never empty.
    #[serde(default)]
    pub feed_id: String,
    /// Region / marketplace code to answer for; empty for the feed's default.
    #[serde(default)]
    pub region: String,
    /// Opaque cursor from the previous page's `nextCursor`; empty for the first.
    #[serde(default)]
    pub cursor: String,
    /// Maximum entries per page; 0 means the store default.
    #[serde(default)]
    pub limit: u32,
}

/// One book on a feed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEntry {
    /// 1-based position on the list as published. Entries with the same rank
    /// are tied.
    #[serde(default)]
    pub rank: u32,
    /// The book's rank on the previous edition of the list; 0 when it is new
    /// or the list does not say.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_rank: Option<u32>,
    /// Weeks (or editions) the book has been on the list; 0 when unknown.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weeks_on_list: Option<u32>,
    /// The book as the list describes it. The shelf places it by its store
    /// edition (this storefront and `productId`). An audio entry is recorded
    /// as a catalog listing like any search hit, so the catalog resolver
    /// joins it to a work by its identifiers (ISBN, ASIN, Open Library ids)
    /// or, with none that match, by a unique title and author match. Matching
    /// print or ebook entries to audio editions goes by identifiers only and
    /// is not done yet.
    #[serde(default)]
    pub hit: CatalogHit,
}

/// Success payload of `readFeed`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedPage {
    /// Publication date of this edition of the list (`YYYY-MM-DD`); empty when
    /// the list is not dated.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_date: Option<String>,
    /// Entries in list order.
    #[serde(default)]
    pub entries: Vec<FeedEntry>,
    /// Cursor for the next page; empty when this is the last.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Purchase hint for SPA / CLI purchase deep-links.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseHint {
    /// Storefront product id.
    #[serde(default)]
    pub product_id: String,
    /// Title when resolved.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Purchase or product-page URL.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Current price in minor units.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_cents: Option<i64>,
    /// ISO currency code for price fields.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// Pre-formatted current price.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_label: Option<String>,
    /// List / MSRP price in minor units.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_price_cents: Option<i64>,
    /// Pre-formatted list price.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_price_label: Option<String>,
    /// Member / Plus price in minor units.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_price_cents: Option<i64>,
    /// Pre-formatted member price.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_price_label: Option<String>,
}

/// Success payload of `ContentSource.purchaseHint`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseHintResult {
    /// False when the guest could not resolve the title (`hint` is empty).
    #[serde(default)]
    pub found: bool,
    /// Purchase hint when `found`.
    #[serde(default)]
    pub hint: PurchaseHint,
    /// Every priced listing a title search matched (`lookup = title`), each
    /// with its full catalog record, so the host can tell recordings apart by
    /// identifiers, credits and kinds rather than by title. Empty for other
    /// lookups and for guests that do not return records; `hint` then stays
    /// the answer.
    #[serde(default)]
    pub records: Vec<PricedRecord>,
}

/// One priced listing returned by a title search.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricedRecord {
    /// The listing's catalog record: identifiers, credits, kinds, language.
    #[serde(default)]
    pub record: CatalogHit,
    /// Its purchase link and prices, as `PurchaseHint` carries them.
    #[serde(default)]
    pub hint: PurchaseHint,
}

/// Params of `ContentSource.purchaseHints`: the titles to price together.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseHintsParams {
    /// One query per title, each as for `purchaseHint`; at most `maxListPage`.
    #[serde(default)]
    pub queries: Vec<PurchaseHintParams>,
}

/// Success payload of `ContentSource.purchaseHints`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseHintsResult {
    /// One answer per query, in the order the queries were sent.
    #[serde(default)]
    pub results: Vec<PurchaseHintResult>,
}

/// The stream one account would download for a title today.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityOffer {
    /// Codec of the offered stream.
    #[serde(default)]
    pub codec: OfferedCodec,
    /// AAC profile when `codec` is `aac`; `unknown` otherwise.
    #[serde(default)]
    pub aac_profile: OfferedAacProfile,
    /// Average bitrate in kbit/s; zero when unknown.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// Sample rate in Hz; zero when unknown.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate_hz: Option<u32>,
    /// Channel count; zero when unknown.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
}

/// Params of `ContentSource.qualityOffers`: the titles one account holds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityOffersParams {
    /// Account whose download would be made.
    #[serde(default)]
    pub account_id: String,
    /// Decrypted credential blob for this account; never log it. Empty when
    /// none is stored.
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub credentials: Option<Vec<u8>>,
    /// The instance's settings as `application/json` (bitrate tier and the
    /// like, which change what a download gets).
    #[serde(default)]
    pub source_config: crate::ExtensibleConfig,
    /// Store product ids, as the account's scan listed them; at most
    /// `maxListPage`.
    #[serde(default)]
    pub title_ids: Vec<String>,
    /// The fetch options a download would carry (DRM path, xHE-AAC), so the
    /// answer names what that download would get.
    #[serde(default)]
    pub fetch: FetchOptions,
    /// As `AccountCredential.refreshKeptElsewhere`, for `credentials`.
    #[serde(default)]
    pub refresh_kept_elsewhere: bool,
}

/// One title's answer in `QualityOffersResult`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleQualityOffer {
    /// False when the store could not say for this title (`offer` is empty).
    #[serde(default)]
    pub found: bool,
    /// What a download would get, when `found`.
    #[serde(default)]
    pub offer: QualityOffer,
}

/// Success payload of `ContentSource.qualityOffers`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityOffersResult {
    /// One answer per title id, in the order they were sent. A short list
    /// leaves the rest unanswered.
    #[serde(default)]
    pub offers: Vec<TitleQualityOffer>,
    /// The account's credentials as the guest holds them after refreshing them
    /// during the call, as in `ScanPage.refreshedCredentials`. Empty when
    /// nothing changed.
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub refreshed_credentials: Option<Vec<u8>>,
}

/// Params of `RemoteLibrary.scanLibrary` (remote library sync).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanLibraryParams {
    /// When true, force a full rescan even if the guest would otherwise
    /// incremental-sync.
    #[serde(default)]
    pub force: bool,
}

/// Params of `Oidc.authenticateUser`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateUserParams {
    /// Integration username / login id.
    #[serde(default)]
    pub username: String,
    /// Integration password; never logged by the host.
    #[serde(default)]
    pub password: String,
}

/// One external user observed by an integration. The host may mint claim
/// tickets without exposing portal details to the guest.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalUser {
    /// Integration provider id (often the plugin id).
    #[serde(default)]
    pub provider: String,
    /// Provider-scoped user id.
    #[serde(default)]
    pub external_user_id: String,
    /// Display name for UI.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Ephemeral remote token (e.g. ABS JWT). Guest-to-host only; never
    /// persisted.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

/// Success payload of `RemoteLibrary.pollEvents`: signals for the host to kick
/// off workflows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventPollResult {
    /// Newly observed external users since the last poll.
    #[serde(default)]
    pub users: Vec<ExternalUser>,
}

/// One listening-progress row. The host upserts into `listening_progress`
/// tagged with the plugin id; plugins never open the library DB.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningProgress {
    /// Provider-scoped user id.
    #[serde(default)]
    pub external_user_id: String,
    /// Provider-scoped item / library id.
    #[serde(default)]
    pub external_item_id: String,
    /// Bookclerk identity row id when already linked.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_id: Option<i64>,
    /// Title text when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Authors string when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    /// Amazon ASIN when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    /// ISBN when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    /// Fractional progress in `0.0..=1.0` when the provider reports it.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    /// Current playback position in seconds.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_time_seconds: Option<f64>,
    /// Total duration in seconds when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
    /// When true, the provider marks the item finished.
    #[serde(default)]
    pub is_finished: bool,
    /// Last listen timestamp as unix milliseconds (UTC).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_listened_at_unix_ms: Option<u64>,
}

/// Success payload of `RemoteLibrary.syncListening`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncListeningResult {
    /// Progress snapshots to upsert.
    #[serde(default)]
    pub items: Vec<ListeningProgress>,
}

/// Guest-published domain event (`EventPublisher.publish`). The host stamps
/// `eventId`, `source` (the plugin id), and `accountId` from the invocation;
/// guests cannot forge either.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEvent {
    /// Snake_case event type; must be listed in `\[\[events.producers\]\]`.
    #[serde(default)]
    pub event_type: String,
    /// Schema version of `payload`, owned by the event type.
    #[serde(default)]
    pub schema_version: u32,
    /// Producer idempotency key, unique per (account, source, eventType) in the
    /// outbox; a repeat returns `PublishOk.duplicate = true` with the earlier id.
    /// Empty publishes unconditionally.
    #[serde(default)]
    pub deduplication_key: String,
    /// Encoded event payload; at most `maxEventPayloadBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub payload: Vec<u8>,
    /// When the producer observed the fact; zero means "now" on the host clock.
    #[serde(default)]
    pub occurred_at_unix_ms: u64,
    /// Trace correlation id; empty inherits `Invocation.correlationId`.
    #[serde(default)]
    pub correlation_id: String,
    /// Id of the event or command that caused this one; empty inherits
    /// `Invocation.causationId`.
    #[serde(default)]
    pub causation_id: String,
}

/// Success payload of `EventPublisher.publish`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishOk {
    /// Outbox event id (new or the earlier row when `duplicate`).
    #[serde(default)]
    pub event_id: String,
    /// True when `deduplicationKey` matched an existing outbox row.
    #[serde(default)]
    pub duplicate: bool,
}

/// Identity of one `PluginWorker.open` invocation. The host issues ids; guests
/// echo `correlationId` / `causationId` onto published events.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invocation {
    /// Unique host-issued invocation id.
    #[serde(default)]
    pub id: String,
    /// Account scope; empty for operator / host-wide invocations.
    #[serde(default)]
    pub account_id: String,
    /// UTC Unix milliseconds; zero when the invocation has no deadline. The host
    /// fence is authoritative.
    #[serde(default)]
    pub deadline_unix_ms: u64,
    /// Trace correlation id; empty when none.
    #[serde(default)]
    pub correlation_id: String,
    /// Id of the event or command that caused this invocation; empty when none.
    #[serde(default)]
    pub causation_id: String,
    /// What the host opens the entrypoints for. `provision` opens an instance
    /// that may not be configured yet: `CONFIG` and `SECRETS` hold what is
    /// stored so far, required settings may be missing, and the host calls
    /// only `Entrypoints.provisioning`.
    #[serde(default)]
    pub purpose: InvocationPurpose,
}

/// One message on a Workers-style queue, delivered by `QueueConsumer.queue`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueMessage {
    /// Outbox row id; stable across redeliveries.
    #[serde(default)]
    pub id: String,
    /// When the producer sent the message (UTC Unix milliseconds).
    #[serde(default)]
    pub timestamp_unix_ms: u64,
    /// Encoded body; at most `maxEventPayloadBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
    /// Body encoding: `json`, `text`, or `bytes`.
    #[serde(default)]
    pub content_type: String,
    /// Delivery counter, starting at 1.
    #[serde(default)]
    pub attempts: u32,
    /// Producer plugin id; empty when the host sent it.
    #[serde(default)]
    pub source: String,
}

/// One `QueueConsumer.queue` delivery: messages from one queue in send order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueBatch {
    /// Queue the messages were sent to.
    #[serde(default)]
    pub queue: String,
    /// Messages in delivery order; the reply carries one `QueueResult` per entry.
    #[serde(default)]
    pub messages: Vec<QueueMessage>,
}

/// Redeliver a queue message later.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueRetry {
    /// Seconds before redelivery; zero applies the consumer's `retry_delay`.
    #[serde(default)]
    pub delay_seconds: u32,
    /// Short human reason.
    #[serde(default)]
    pub reason: String,
}

/// Per-message outcome inside a `QueueConsumer.queue` batch reply.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum QueueResult {
    /// Handled; the host marks the message delivered.
    #[default]
    Ack,
    /// Redeliver later.
    Retry(QueueRetry),
}

/// Success payload of `QueueConsumer.queue`: exactly one entry per
/// `QueueBatch.messages` entry, in order. A short list is a host-side error
/// and the missing tail is retried.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueBatchOk {
    /// Per-message outcomes in delivery order.
    #[serde(default)]
    pub results: Vec<QueueResult>,
}

/// One message to send through a `\[\[queues.producers\]\]` binding.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSendMessage {
    /// Encoded body; at most `maxEventPayloadBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
    /// Body encoding: `json` (default when empty), `text`, or `bytes`.
    #[serde(default)]
    pub content_type: String,
    /// Seconds before the message may be delivered; zero means now.
    #[serde(default)]
    pub delay_seconds: u32,
}

/// Success payload of `QueueProducer.send` / `sendBatch`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSendOk {
    /// Outbox row ids in send order.
    #[serde(default)]
    pub message_ids: Vec<String>,
}

/// Expiration and metadata for `KvNamespace.put`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvPutOptions {
    /// Absolute expiry (UTC Unix milliseconds); zero means none.
    #[serde(default)]
    pub expiration_unix_ms: u64,
    /// Relative expiry in seconds from the write; zero means none. Ignored when
    /// `expirationUnixMs` is set.
    #[serde(default)]
    pub expiration_ttl_seconds: u64,
    /// Opaque JSON metadata text, at most `maxKvMetadataBytes`; empty means none.
    #[serde(default)]
    pub metadata: String,
}

/// Success payload of `KvNamespace.get`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvGetOk {
    /// True when the key exists and has not expired.
    #[serde(default)]
    pub found: bool,
    /// Stored value; empty when not found.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub value: Vec<u8>,
    /// Stored metadata JSON text; empty when none.
    #[serde(default)]
    pub metadata: String,
    /// Absolute expiry (UTC Unix milliseconds); zero means none.
    #[serde(default)]
    pub expiration_unix_ms: u64,
}

/// Success payload of `KvNamespace.put`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvPutOk {
    /// Effective absolute expiry (UTC Unix milliseconds); zero means none.
    #[serde(default)]
    pub expiration_unix_ms: u64,
}

/// Success payload of `KvNamespace.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvDeleteOk {
    /// True when a live value existed before the delete.
    #[serde(default)]
    pub existed: bool,
}

/// Page request for `KvNamespace.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvListOptions {
    /// Only keys starting with this prefix; empty means all.
    #[serde(default)]
    pub prefix: String,
    /// Opaque cursor from a previous page; empty means the first page.
    #[serde(default)]
    pub cursor: String,
    /// Most keys to return; zero means the host default, at most `maxListPage`.
    #[serde(default)]
    pub limit: u32,
}

/// One key on a `KvNamespace.list` page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvListKey {
    /// Key name.
    #[serde(default)]
    pub key: String,
    /// Stored metadata JSON text; empty when none.
    #[serde(default)]
    pub metadata: String,
    /// Absolute expiry (UTC Unix milliseconds); zero means none.
    #[serde(default)]
    pub expiration_unix_ms: u64,
}

/// Success payload of `KvNamespace.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvListOk {
    /// Keys in lexical order.
    #[serde(default)]
    pub keys: Vec<KvListKey>,
    /// True when no further page exists.
    #[serde(default)]
    pub list_complete: bool,
    /// Cursor for the next page; empty when `listComplete`.
    #[serde(default)]
    pub cursor: String,
}

/// One fire of a `\[triggers\] crons` schedule (`scheduled(controller)`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledController {
    /// The schedule that fired, normalized to single spaces (`0 3 * * MON`).
    #[serde(default)]
    pub cron: String,
    /// Fire time, UTC unix milliseconds (always a whole minute). Retries of
    /// one fire keep it.
    #[serde(default)]
    pub scheduled_time: u64,
    /// Durable id of this fire, stable across retries; dedupe on it.
    #[serde(default)]
    pub fire_id: String,
    /// Failure attempt, starting at 1.
    #[serde(default)]
    pub attempt: u32,
    /// UTC unix milliseconds. Host fence/lease is authoritative; this hint must
    /// not outlive the fence.
    #[serde(default)]
    pub deadline_unix_ms: u64,
}

/// Params of `MetadataProvider.lookup`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataLookupParams {
    /// Identifiers naming the wanted edition or work; never empty. A provider
    /// ignores schemes it does not serve.
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Marketplace to answer for (`us`, `uk`, ...) when the provider is
    /// regional.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marketplace: Option<String>,
    /// Most records to return; the provider picks a small default when absent.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Params of `MetadataProvider.search`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataSearchParams {
    /// Title to match; never empty.
    #[serde(default)]
    pub title: String,
    /// Author display name to narrow the match when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Preferred content language code when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Marketplace to answer for when the provider is regional.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marketplace: Option<String>,
    /// Most records to return; the provider picks a small default when absent.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Params of `MetadataProvider.chapters`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataChaptersParams {
    /// Identifiers of one edition (an ASIN for Audnexus); never empty.
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Marketplace to answer for when the provider is regional.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marketplace: Option<String>,
}

/// One edition as a metadata provider describes it: the same structured
/// fields as `CatalogHit`, without store pricing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataRecord {
    /// Primary title.
    #[serde(default)]
    pub title: String,
    /// Subtitle when distinct from `title`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Long description / blurb when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Cover image URL.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// The provider's page for this record.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Publisher name when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Runtime in whole minutes when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_minutes: Option<u32>,
    /// Publication date string as the provider prints it.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Genre labels as the source gives them, ladders whole.
    #[serde(default)]
    pub genres: Vec<GenreLabel>,
    /// Content language code when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Whether the edition is abridged when the provider says so.
    #[serde(default)]
    pub abridgement: Abridgement,
    /// Kind of work the record describes.
    #[serde(default)]
    pub work_kind: WorkKind,
    /// How the work is realised in this edition.
    #[serde(default)]
    pub expression_kind: ExpressionKind,
    /// Carrier of this edition.
    #[serde(default)]
    pub media_kind: MediaKind,
    /// External identifiers (ISBN, ASIN, OpenLibrary ids).
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Credited contributors in billing order.
    #[serde(default)]
    pub credits: Vec<Credit>,
    /// Series the work belongs to.
    #[serde(default)]
    pub series_entries: Vec<SeriesEntry>,
    /// Aggregate rating when the provider publishes one.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_overall: Option<f64>,
    /// Number of ratings behind `ratingOverall` when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_count: Option<u32>,
}

/// Success payload of `MetadataProvider.lookup` / `search`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataRecords {
    /// Records in the provider's relevance order; empty when nothing matched.
    #[serde(default)]
    pub records: Vec<MetadataRecord>,
}

/// One chapter in a provider's chapter layout. Chapters are listed in
/// pre-order: a chapter with `depth` n + 1 is nested under the nearest
/// earlier chapter with `depth` n.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataChapter {
    /// Chapter title.
    #[serde(default)]
    pub title: String,
    /// Start offset in milliseconds from the beginning of the title.
    #[serde(default)]
    pub start_ms: u64,
    /// Length in milliseconds when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_ms: Option<u64>,
    /// Nesting depth; 0 for a top-level chapter.
    #[serde(default)]
    pub depth: u32,
}

/// Success payload of `MetadataProvider.chapters`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataChapters {
    /// False when the provider has no chapter layout for the edition.
    #[serde(default)]
    pub found: bool,
    /// Chapters in pre-order; empty when not `found`.
    #[serde(default)]
    pub chapters: Vec<MetadataChapter>,
    /// Length of the store's spoken brand intro in milliseconds when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand_intro_ms: Option<u64>,
    /// Length of the store's spoken brand outro in milliseconds when known.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand_outro_ms: Option<u64>,
    /// Total runtime the layout was measured against, in milliseconds.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_ms: Option<u64>,
    /// Whether the provider marks the offsets as exact rather than estimated.
    #[serde(default)]
    pub accurate: bool,
}

/// Params of `MediaDownloader.downloadMedia`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDownloadParams {
    /// Absolute `https://` URLs to fetch, at most `maxDownloadUrls`; never empty.
    /// The host has already checked each one against its URL policy.
    #[serde(default)]
    pub urls: Vec<String>,
    /// Largest body, in bytes, the host accepts for one URL; at most
    /// `maxImageBytes` for images and `maxAudioBytes` for audio. The sink refuses a larger body, which fails that URL
    /// only.
    #[serde(default)]
    pub max_bytes: u32,
    /// Conditional request headers per URL, in the same order as `urls`, from
    /// the host's cached copy. Empty, or shorter than `urls`, means the
    /// remaining URLs are fetched unconditionally.
    #[serde(default)]
    pub conditions: Vec<DownloadCondition>,
    /// What the URLs name: cover art (the default) or a storefront's audio
    /// sample (`CatalogHit.sampleUrl`). A fetcher sends a matching `Accept`
    /// header and refuses a body whose `Content-Type` names something else;
    /// the host checks and re-encodes either kind regardless.
    #[serde(default)]
    pub media: RemoteMedia,
}

/// Validators the host already holds for one URL, sent as conditional request
/// headers so an unchanged image costs a `304` instead of its body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadCondition {
    /// `If-None-Match` value: the `ETag` the host stored, verbatim; empty for
    /// none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
    /// `If-Modified-Since` value: the `Last-Modified` the host stored,
    /// verbatim; empty for none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_modified_since: Option<String>,
}

/// What happened to one requested URL.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadResult {
    /// The requested URL, verbatim.
    #[serde(default)]
    pub url: String,
    /// Whether the body was put into the sink under this URL's index.
    #[serde(default)]
    pub stored: bool,
    /// `Content-Type` the server sent. Advisory: the host sniffs the bytes.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Why nothing was stored (HTTP status, size cap, timeout, refused host).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The server answered `304 Not Modified` to the URL's conditions: nothing
    /// was put into the sink and the host's copy is still current.
    #[serde(default)]
    pub not_modified: bool,
    /// `ETag` the server sent, verbatim. Advisory: the host parses and caps it.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// `Last-Modified` the server sent, verbatim.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// `Cache-Control` the server sent, verbatim (several lines joined with
    /// `, `).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<String>,
    /// `Expires` the server sent, verbatim.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// `Date` the server sent, verbatim.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// `Age` the server (or a cache in front of it) sent, verbatim.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<String>,
    /// HTTP status of the final response when the server answered but nothing
    /// was stored because of that answer (for example `404` for an image that
    /// does not exist). Absent when something else stopped the download (a
    /// timeout, a refused host, the size cap) or a body was stored. The host
    /// answers its own clients `404` for a `404` or `410` here instead of a
    /// gateway failure.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

/// Success payload of `MediaDownloader.downloadMedia`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadResults {
    /// One entry per requested URL, in request order.
    #[serde(default)]
    pub downloads: Vec<DownloadResult>,
}

/// What one metadata file says about the edition it sits beside. A field the
/// file does not state is left out of `present` and means "unknown", never
/// "cleared"; a field in `present` with an empty value means the file states
/// that it is empty. The host checks every value against the `maxMetadataFile*`
/// caps and refuses a record that states a field its dialect does not carry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFileRecord {
    /// Fields the file states, each at most once; at most the fields the
    /// dialect declares.
    #[serde(default)]
    pub present: Vec<MetadataField>,
    /// Primary title.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Subtitle when distinct from `title`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Long description / blurb; at most `maxMetadataFileDescriptionBytes`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Publisher name.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Publication date as `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Content language as the file prints it (a code or a name).
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Genre labels in file order.
    #[serde(default)]
    pub genres: Vec<String>,
    /// Free tags in file order.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Whether the edition is abridged; `unknown` when the file does not say.
    #[serde(default)]
    pub abridgement: Abridgement,
    /// How the work is realised; `unspecified` when the file does not say.
    #[serde(default)]
    pub expression_kind: ExpressionKind,
    /// External identifiers the file carries.
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Credited contributors in billing order, only in the roles `creditRoles`
    /// names.
    #[serde(default)]
    pub credits: Vec<Credit>,
    /// Credit roles the file states, each at most once. A role listed here
    /// with no credit means the file states nobody in that role; a role left
    /// out is unknown. Empty unless `present` holds `credits`.
    #[serde(default)]
    pub credit_roles: Vec<CreditRole>,
    /// Series the work belongs to.
    #[serde(default)]
    pub series_entries: Vec<SeriesEntry>,
    /// Chapter layout in pre-order (see `MetadataChapter`); at most
    /// `maxMetadataFileChapters`, starts never decreasing.
    #[serde(default)]
    pub chapters: Vec<MetadataChapter>,
    /// Running time in milliseconds.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Whether the edition is explicit (adult) content; `unknown` when the
    /// file does not say.
    #[serde(default)]
    pub explicitness: Explicitness,
}

/// Params of `MetadataFiles.parse`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFileParseParams {
    /// Dialect id from the manifest's `\[\[metadata_files.dialects\]\]` that the
    /// host routed the file to.
    #[serde(default)]
    pub dialect: String,
    /// The file's name without any folder (`metadata.json`, `Book.opf`).
    #[serde(default)]
    pub file_name: String,
    /// The whole file; at most `maxMetadataFileBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub bytes: Vec<u8>,
}

/// Success payload of `MetadataFiles.parse`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFileParsed {
    /// What the file says.
    #[serde(default)]
    pub record: MetadataFileRecord,
}

/// One audio file of the edition a sidecar describes, for formats that name
/// their audio (a CUE sheet's `FILE` lines).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataAudioFile {
    /// The file's name without any folder, as it sits next to the sidecar.
    #[serde(default)]
    pub name: String,
    /// Running time in milliseconds; 0 when the host does not know it.
    #[serde(default)]
    pub duration_ms: u64,
}

/// Params of `MetadataFiles.render`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFileRenderParams {
    /// Dialect id from the manifest; one that declares `writes = true`.
    #[serde(default)]
    pub dialect: String,
    /// Values to write. Only the fields in `fields` are read from it.
    #[serde(default)]
    pub record: MetadataFileRecord,
    /// Fields to set, each at most once and all declared by the dialect. A
    /// listed field with an empty value removes it from the file.
    #[serde(default)]
    pub fields: Vec<MetadataField>,
    /// The file as it is now; empty when the host is creating it. Everything
    /// the dialect does not change (unknown keys, comments, other fields) is
    /// kept. At most `maxMetadataFileBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub existing: Vec<u8>,
    /// The edition's audio files in playback order, at most
    /// `maxMetadataAudioFiles`; empty when the host has none or does not know
    /// them. Chapter starts in `record` count from the start of the first file.
    #[serde(default)]
    pub audio_files: Vec<MetadataAudioFile>,
}

/// Success payload of `MetadataFiles.render`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFileRendered {
    /// The new file; at most `maxMetadataFileBytes`. Empty when the dialect has
    /// nothing left to write; the host decides whether to remove the file.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub bytes: Vec<u8>,
}

/// One labelled value shown with a notification.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationField {
    /// Label; at most `maxNotificationTitleBytes`.
    #[serde(default)]
    pub name: String,
    /// Value; at most `maxNotificationFieldBytes`.
    #[serde(default)]
    pub value: String,
}

/// A message the host rendered for one notification. Every link is built
/// from the library's public origin, never from a request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationMessage {
    /// Host-assigned id, the same on every destination's copy; plugins use it
    /// as an idempotency key where the service takes one.
    #[serde(default)]
    pub notification_id: String,
    /// Notification type id (`job_failed`, `<plugin>:sync_failed`).
    #[serde(default)]
    pub notification_type: String,
    /// How urgent it is.
    #[serde(default)]
    pub severity: NotificationSeverity,
    /// Short title; at most `maxNotificationTitleBytes`.
    #[serde(default)]
    pub title: String,
    /// Plain-text body; at most `maxNotificationTextBytes`.
    #[serde(default)]
    pub text: String,
    /// Markdown body for chat services; at most `maxNotificationTextBytes`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    /// Minimal HTML body for email; at most `maxNotificationHtmlBytes`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// Absolute `https` (or loopback `http`) link into the library.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Labelled values, at most `maxNotificationFields`.
    #[serde(default)]
    pub fields: Vec<NotificationField>,
    /// Messages with one group key may be threaded or collapsed together.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_key: Option<String>,
    /// Alert lifecycle step; `none` for a one-off message.
    #[serde(default)]
    pub alert_action: NotificationAlertAction,
    /// Alert this message opens or closes; required unless `alertAction` is
    /// `none`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert_key: Option<String>,
    /// True when the body carries a secret (an account-mail link): the plugin
    /// and SDKs must never log it.
    #[serde(default)]
    pub sensitive: bool,
    /// The library's home page (`https://library.example.com/`), built from its
    /// public origin like `link`; absent when no public origin is set. Email
    /// footers link to it.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_origin: Option<String>,
    /// One-click unsubscribe link (RFC 8058) for a patron notification sent to
    /// one patron's personal address, built from the public origin like `link`:
    /// a POST of `List-Unsubscribe=One-Click` to it turns this notification
    /// type off at this address, and a GET shows a confirmation page. Absent
    /// for channel destinations, account mail and when the public origin is
    /// not set or not `https`. Email notifiers put it in `List-Unsubscribe`
    /// with `List-Unsubscribe-Post` and link it from the footer. The URL is a
    /// credential (its token turns the type off without signing in): the
    /// plugin and SDKs must never log it, even when `sensitive` is false.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsubscribe_url: Option<String>,
}

/// Where a `Notifier.send` goes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyDestination {
    /// Channel or personal destination.
    #[serde(default)]
    pub kind: NotifyDestinationKind,
    /// Host id of the destination, stable across sends.
    #[serde(default)]
    pub destination_id: String,
    /// Personal address as a JSON object of the fields the manifest's
    /// `\[\[notifier.address_fields\]\]` declare; empty for a channel. At most
    /// `maxNotifierAddressBytes`. May hold secrets; never logged.
    #[serde(default)]
    pub address_json: String,
}

/// Params of `Notifier.send`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifySendParams {
    /// What to send.
    #[serde(default)]
    pub message: NotificationMessage,
    /// Where to send it.
    #[serde(default)]
    pub destination: NotifyDestination,
}

/// Success payload of `Notifier.send`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifySent {
    /// The service's id for the delivered message, when it gives one.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

/// Params of `Notifier.validateDestination`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyValidateParams {
    /// Address document as the patron entered it; at most
    /// `maxNotifierAddressBytes`.
    #[serde(default)]
    pub address_json: String,
}

/// Success payload of `Notifier.validateDestination`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyValidated {
    /// Normalised address document the host saves; at most
    /// `maxNotifierAddressBytes`.
    #[serde(default)]
    pub address_json: String,
    /// Short label shown to the patron (`a***@example.com`); never a secret.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Params of `Notifier.checkDeliverability`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyDeliverabilityParams {
    /// The host's `test` notification, rendered as a real one is, so the
    /// checkers score the plugin's real output.
    #[serde(default)]
    pub message: NotificationMessage,
}

/// One checker's result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyDeliverabilityCheck {
    /// Service name (`Postmark spam check`); at most `maxNotificationTitleBytes`.
    #[serde(default)]
    pub service: String,
    /// How it came out.
    #[serde(default)]
    pub outcome: NotifyCheckOutcome,
    /// One-line result (`SpamAssassin score 0.8; under 5 passes`); at most
    /// `maxNotificationFieldBytes`.
    #[serde(default)]
    pub summary: String,
    /// Absolute `https` link to the service's full report, when it has one.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_url: Option<String>,
}

/// One thing the operator can do, merged from every check.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyDeliverabilityAdvice {
    /// `failed` is a fix, `warning` an improvement, `passed` what is already
    /// right; never `skipped`.
    #[serde(default)]
    pub outcome: NotifyCheckOutcome,
    /// Short heading; at most `maxNotificationTitleBytes`.
    #[serde(default)]
    pub title: String,
    /// What to change and where; at most `maxNotificationFieldBytes`.
    #[serde(default)]
    pub detail: String,
    /// The `service` names of the checks that raised it.
    #[serde(default)]
    pub sources: Vec<String>,
}

/// Success payload of `Notifier.checkDeliverability`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyDeliverabilityReport {
    /// One entry per checker, at most `maxDeliverabilityChecks`.
    #[serde(default)]
    pub checks: Vec<NotifyDeliverabilityCheck>,
    /// Merged advice, most urgent first; at most `maxDeliverabilityAdvice`.
    #[serde(default)]
    pub advice: Vec<NotifyDeliverabilityAdvice>,
}

/// Params of `NotificationRaiser.raise`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyRaiseParams {
    /// Type id from the plugin's `\[\[notifications.types\]\]` (without the plugin
    /// prefix the host adds).
    #[serde(default)]
    pub notification_type: String,
    /// Labelled values, at most `maxNotificationFields`.
    #[serde(default)]
    pub fields: Vec<NotificationField>,
    /// Patron the notification is for; required for a patron-audience type
    /// and must be inside the invocation's account scope; empty otherwise.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patron_id: Option<String>,
    /// Path inside the library the notification links to (starts with `/`);
    /// the host prefixes the public origin.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_path: Option<String>,
    /// Messages with one group key may be threaded or collapsed together.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_key: Option<String>,
    /// Alert lifecycle step; `none` for a one-off notification.
    #[serde(default)]
    pub alert_action: NotificationAlertAction,
    /// Alert this raise opens or closes; required unless `alertAction` is
    /// `none`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert_key: Option<String>,
}

/// Success payload of `NotificationRaiser.raise`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyRaised {
    /// Host-assigned notification id.
    #[serde(default)]
    pub notification_id: String,
}

/// One model an `ai` plugin serves.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModel {
    /// Model id within the plugin (`bekko-a8m`): lowercase letters, digits,
    /// `.`, `_` and `-`. Callers name it `@<plugin id>/<model id>`; the whole
    /// name is at most `maxAiModelNameBytes`.
    #[serde(default)]
    pub model_id: String,
    /// The model's one task.
    #[serde(default)]
    pub task: AiTask,
    /// Digest of everything that decides the output: weights, tokenizer and
    /// the language packs loaded. Outputs are comparable only when it matches.
    #[serde(default)]
    pub revision: String,
    /// Text embeddings: numbers per vector, at most `maxAiEmbedDimensions`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<u32>,
    /// Text embeddings: tokens read from one text; the rest is cut off.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// BCP 47 tags of the languages the model is loaded for, at most
    /// `maxAiLanguages`; empty when it has no language packs.
    #[serde(default)]
    pub languages: Vec<String>,
}

/// Success payload of `AiModels.models`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelList {
    /// Served models, at most `maxAiModels`, each `modelId` once.
    #[serde(default)]
    pub models: Vec<AiModel>,
}

/// One text to embed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiEmbedText {
    /// The text, at most `maxAiEmbedTextBytes`; never empty.
    #[serde(default)]
    pub text: String,
    /// Document or query.
    #[serde(default)]
    pub role: AiTextRole,
}

/// Input of the `textEmbeddings` task.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTextEmbeddingsInput {
    /// Texts to embed, 1 to `maxAiEmbedTexts`.
    #[serde(default)]
    pub texts: Vec<AiEmbedText>,
}

/// Output of the `textEmbeddings` task.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTextEmbeddingsOutput {
    /// Numbers per vector; equals the model's `AiModel.dimensions`.
    #[serde(default)]
    pub dimensions: u32,
    /// One vector per input text, in input order: `dimensions` little-endian
    /// IEEE 754 32-bit floats each, concatenated. Every number is finite.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub vectors: Vec<u8>,
    /// `AiModel.revision` of the model that made the vectors.
    #[serde(default)]
    pub revision: String,
    /// Indexes (into the input texts, ascending, each once) of the texts
    /// where the tokenizer met text outside the loaded language packs and
    /// fell back to smaller pieces; such a vector should be recomputed after
    /// the missing pack is added.
    #[serde(default)]
    pub fallbacks: Vec<u32>,
}

/// Input to one model run: one field per `AiTask`, and exactly one is set
/// (the others are null). A new task appends a field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiInput {
    /// `textEmbeddings` task.
    #[serde(default)]
    pub text_embeddings: AiTextEmbeddingsInput,
}

/// Output of one model run: one field per `AiTask`, and exactly one is set
/// (the others are null). A new task appends a field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiOutput {
    /// `textEmbeddings` task.
    #[serde(default)]
    pub text_embeddings: AiTextEmbeddingsOutput,
}

/// Params of `AiModels.run` and `AiRunner.run`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiRunParams {
    /// On `AiModels.run`, the plugin's own `AiModel.modelId`. On
    /// `AiRunner.run`, `@<plugin id>/<model id>` or a task alias
    /// (`@library/text-embeddings`: the model the library chose for the task).
    #[serde(default)]
    pub model: String,
    /// The input; the field set must match the model's task.
    #[serde(default)]
    pub input: AiInput,
}

/// Success payload of a model run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiRunOk {
    /// The output; the field set matches the model's task.
    #[serde(default)]
    pub output: AiOutput,
    /// Full name of the model that ran (`@<plugin id>/<model id>`), so a
    /// caller that used a task alias knows what answered. Set by the host on
    /// `AiRunner.run`; empty on `AiModels.run`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// One WebSocket message, or one chunk of a `tls://` stream (always
/// `binary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum SocketFrame {
    /// Text message, UTF-8.
    Text(String),
    /// Binary message.
    Binary(Vec<u8>),
}

impl Default for SocketFrame {
    fn default() -> Self {
        Self::Text(Default::default())
    }
}

/// One request header on `Sockets.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketHeader {
    /// Header name; the broker refuses hop-by-hop and WebSocket handshake names.
    #[serde(default)]
    pub name: String,
    /// Header value. May carry a credential: the host never logs it.
    #[serde(default)]
    pub value: String,
}

/// A heartbeat the broker answers itself: when `request` arrives byte for byte,
/// it sends `response` and does not wake the guest.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketAutoResponse {
    /// Frame to match, at most `maxSocketAutoResponseBytes`.
    #[serde(default)]
    pub request: SocketFrame,
    /// Frame to send back, at most `maxSocketAutoResponseBytes`.
    #[serde(default)]
    pub response: SocketFrame,
}

/// Arguments of `Sockets.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketConnectRequest {
    /// `wss://` or `ws://` URL, at most `maxSocketUrlBytes`, or
    /// `tls://host:port` for a raw TLS byte stream (port required, nothing
    /// after it). The host must be on the plugin's network grant; a `tls://`
    /// stream needs a `tcp` grant for that host and port.
    #[serde(default)]
    pub url: String,
    /// Requested subprotocols, at most `maxSocketHeaders`; on a `tls://`
    /// stream, the ALPN protocol ids to offer (visible ASCII, 1 to 255 bytes).
    #[serde(default)]
    pub protocols: Vec<String>,
    /// Extra request headers, at most `maxSocketHeaders`; none on `tls://`.
    #[serde(default)]
    pub headers: Vec<SocketHeader>,
    /// Heartbeats the broker answers, at most `maxSocketAutoResponses`; none on
    /// `tls://`.
    #[serde(default)]
    pub auto_responses: Vec<SocketAutoResponse>,
    /// Initial attachment, at most `maxSocketAttachmentBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub attachment: Vec<u8>,
    /// `tls://` only: DER root certificates, at most `maxSocketTrustAnchors` of
    /// at most `maxSocketTrustAnchorBytes` each, that the server's chain must
    /// end in instead of Mozilla's roots, for a service that signs its own
    /// (an ngrok or Cloudflare Tunnel agent endpoint). Empty uses Mozilla's.
    #[serde(default)]
    pub trust_anchors: Vec<Vec<u8>>,
    /// `tls://` only: the DNS name to send as SNI and to check the server's
    /// certificate against, for an endpoint reached at one name that answers
    /// for another (a Cloudflare Tunnel edge, dialed at `region1.v2.argotunnel.com`
    /// and serving `h2.cftunnel.com`). It must be on a `tcp` grant for the
    /// URL's port too, so it can't route past the grant by name. At most
    /// `maxSocketServerNameBytes`; empty uses the URL's host.
    #[serde(default)]
    pub server_name: String,
}

/// One open host-brokered socket.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketInfo {
    /// Host-minted socket id, stable for the socket's life.
    #[serde(default)]
    pub socket: String,
    /// URL the socket was opened to, without credentials.
    #[serde(default)]
    pub url: String,
    /// Subprotocol the server chose (on `tls://`, the negotiated ALPN id);
    /// empty when none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// Current attachment.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub attachment: Vec<u8>,
}

/// Success payload of `Sockets.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketList {
    /// Open sockets, oldest first.
    #[serde(default)]
    pub sockets: Vec<SocketInfo>,
}

/// What a guest asks of the host after handling one pushed message.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketMessageOk {
    /// True asks the host to call `Integration.pollEvents` now, while the
    /// guest is awake, instead of at the next scheduled poll: the message
    /// announced something the poll hands over (a new user). The host ignores
    /// it for a plugin whose host schedules no poll.
    #[serde(default)]
    pub poll_events: bool,
}

/// Argument of `SocketHandler.message`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketMessage {
    /// Socket the message arrived on.
    #[serde(default)]
    pub socket: String,
    /// The message.
    #[serde(default)]
    pub frame: SocketFrame,
    /// The socket's attachment when the message arrived.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub attachment: Vec<u8>,
}

/// Argument of `SocketHandler.closed`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketClosed {
    /// Socket that closed; its id is not reused.
    #[serde(default)]
    pub socket: String,
    /// WebSocket close code; 1006 when the connection dropped without one.
    #[serde(default)]
    pub code: u16,
    /// Close reason the peer sent; empty when none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// True when the close handshake completed.
    #[serde(default)]
    pub clean: bool,
    /// The socket's last attachment.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub attachment: Vec<u8>,
}

/// One header field on an `Origin.fetch` request or response.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginHeader {
    /// Field name, an HTTP token; the host refuses hop-by-hop names.
    #[serde(default)]
    pub name: String,
    /// Field value, visible ASCII, spaces and tabs. May carry a credential (a
    /// cookie, an authorization): the host never logs it.
    #[serde(default)]
    pub value: String,
}

/// The head of one public request a relay `ingress` plugin carries
/// (`Origin.fetch`). Its scheme is `https` and its authority is the library's
/// public origin; neither is the plugin's to choose.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginRequest {
    /// Request method, an HTTP token (`GET`, `PUT`, ...).
    #[serde(default)]
    pub method: String,
    /// Path and query in origin form (`/api/status?x=1`), at most
    /// `maxOriginTargetBytes`.
    #[serde(default)]
    pub target: String,
    /// Request header fields in order, at most `maxOriginHeaders` and
    /// `maxOriginHeaderBytes`. `host` and forwarding headers are ignored.
    #[serde(default)]
    pub headers: Vec<OriginHeader>,
    /// IP address of the client, from the provider's own connection metadata;
    /// empty when the provider gives none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_address: Option<String>,
}

/// The library's answer to an `Origin.connect` it did not upgrade: an
/// ordinary response (`401`, `403`, `404`, ...) for the plugin to hand back
/// to the client.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginRefusal {
    /// HTTP status code, 200 to 599 and never `101`.
    #[serde(default)]
    pub status: u16,
    /// Response header fields in order, at most `maxOriginHeaders` and
    /// `maxOriginHeaderBytes`.
    #[serde(default)]
    pub headers: Vec<OriginHeader>,
    /// Response body, at most `maxOriginRefusalBodyBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
}

/// Success payload of `Origin.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum OriginConnected {
    /// The library accepted the upgrade; the socket is open in
    /// `Bindings.sockets`. Its `protocol` is the subprotocol the library
    /// chose.
    Socket(SocketInfo),
    /// The library answered without upgrading.
    Refused(OriginRefusal),
}

impl Default for OriginConnected {
    fn default() -> Self {
        Self::Socket(Default::default())
    }
}

/// Success payload of `Ingress.start`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngressStarted {
    /// The public origin now serving: `https://` and a host name, no port, path
    /// or trailing slash, at most `maxIngressOriginBytes` after the scheme.
    #[serde(default)]
    pub origin: String,
}

/// Success payload of `Webhooks.url`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookUrl {
    /// Absolute `https://` URL; empty when the library cannot be reached from
    /// the Internet or webhooks are turned off, and the plugin should use its
    /// fallback.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Arguments of `Webhooks.pull`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookPullRequest {
    /// `\[\[webhooks\]\]` name.
    #[serde(default)]
    pub name: String,
    /// Most deliveries to lease, 1 to `maxWebhookPullBatch`.
    #[serde(default)]
    pub batch_size: u32,
    /// How long leased deliveries stay hidden from the next pull, in
    /// milliseconds, at most `maxWebhookVisibilityMs`; zero means one minute.
    #[serde(default)]
    pub visibility_timeout_ms: u32,
}

/// One request header kept with a delivery.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookHeader {
    /// Lowercase header name, one the row's `headers` names or `content-type`.
    #[serde(default)]
    pub name: String,
    /// Header value as received.
    #[serde(default)]
    pub value: String,
}

/// One stored request, leased to the guest.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDelivery {
    /// Lease id for `ack`, at most `maxWebhookLeaseIdBytes`; a new one each
    /// time the delivery is pulled.
    #[serde(default)]
    pub lease_id: String,
    /// When the host stored the request, in Unix milliseconds.
    #[serde(default)]
    pub received_at_unix_ms: u64,
    /// How many times this delivery has been pulled, counting this one.
    #[serde(default)]
    pub attempt: u32,
    /// Kept request headers, in the order the row names them.
    #[serde(default)]
    pub headers: Vec<WebhookHeader>,
    /// Request body as received, at most the row's `max_body_bytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
}

/// Success payload of `Webhooks.pull`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookPullPage {
    /// Leased deliveries, oldest first.
    #[serde(default)]
    pub deliveries: Vec<WebhookDelivery>,
    /// True when the host dropped deliveries for this webhook since the last
    /// pull (the waiting cap was full or a delivery expired unacknowledged):
    /// the guest should treat what it follows as incomplete.
    #[serde(default)]
    pub missed: bool,
}

/// Success payload of `Ingress.health`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngressHealth {
    /// True when the address is serving.
    #[serde(default)]
    pub serving: bool,
    /// Why it is not serving, for the operator; empty when serving.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Arguments of `Webhooks.ack`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookAckRequest {
    /// `\[\[webhooks\]\]` name.
    #[serde(default)]
    pub name: String,
    /// Leases whose deliveries are done and are deleted.
    #[serde(default)]
    pub acks: Vec<String>,
    /// Leases whose deliveries the next pull offers again.
    #[serde(default)]
    pub retries: Vec<String>,
}

/// Argument of `WebhookHandler.delivered`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDelivered {
    /// `\[\[webhooks\]\]` name.
    #[serde(default)]
    pub name: String,
    /// Deliveries waiting for this webhook when the host called.
    #[serde(default)]
    pub waiting: u32,
}

/// A short-lived credential for one guided setup run. The host never stores
/// or logs it; the plugin uses it only during the call.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionGrant {
    /// Kind of grant.
    #[serde(default)]
    pub kind: ProvisionGrantKind,
    /// The token; empty for `none`. At most `maxProvisionTokenBytes`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// When the token expires (UTC Unix milliseconds); zero when unknown or it
    /// does not expire.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_unix_ms: Option<u64>,
}

/// Arguments of `Provisioning.provision`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionRequest {
    /// The operator's grant; never `none`.
    #[serde(default)]
    pub grant: ProvisionGrant,
    /// The operator's choices as a JSON object keyed by `\[provisioning\] inputs`
    /// setting keys (`{"bucket": "books"}`); `{}` when none were asked for.
    #[serde(default)]
    pub inputs_json: String,
}

/// One credential a guided setup returns for the host to seal.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionedSecret {
    /// A `secret` setting key listed in `\[provisioning\] outputs`.
    #[serde(default)]
    pub key: String,
    /// The credential, at most `maxProvisionSecretBytes`.
    #[serde(default)]
    pub value: String,
}

/// Success payload of `Provisioning.provision`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provisioned {
    /// Non-secret settings to store, as a JSON object keyed by setting keys
    /// listed in `\[provisioning\] outputs`; at most `maxProvisionSettingsBytes`.
    #[serde(default)]
    pub settings_json: String,
    /// Credentials to seal; each key at most once.
    #[serde(default)]
    pub secrets: Vec<ProvisionedSecret>,
    /// Short lines for the setup screen ("Created bucket books"), at most
    /// `maxProvisionSummaryLines` of `maxProvisionSummaryLineBytes`. Never a
    /// credential.
    #[serde(default)]
    pub summary: Vec<String>,
}

/// Params of `ContentSource.refreshCredentials`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshCredentialsParams {
    /// Account whose sign-in to refresh.
    #[serde(default)]
    pub account_id: String,
    /// Decrypted credential blob for this account; never log it.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub credentials: Vec<u8>,
    /// The instance's settings as `application/json`.
    #[serde(default)]
    pub source_config: crate::ExtensibleConfig,
    /// Refresh when the access token expires within this many milliseconds
    /// (`0` refreshes only an expired token; the largest value always
    /// refreshes).
    #[serde(default)]
    pub refresh_within_ms: u64,
}

/// Success payload of `ContentSource.refreshCredentials`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshCredentialsResult {
    /// The account's credentials after the refresh, as in
    /// `ScanPage.refreshedCredentials`; empty when nothing changed. At most
    /// `maxRefreshedCredentialBytes`.
    /// `None` when absent (wire zero value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::json_bytes::opt_b64"
    )]
    pub refreshed_credentials: Option<Vec<u8>>,
    /// When the access token the guest now holds expires, UTC Unix
    /// milliseconds; absent when the store does not say.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_unix_ms: Option<u64>,
}

/// Arguments of `Provisioning.deprovision`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeprovisionRequest {
    /// The operator's grant, or kind `none` to use the stored secrets.
    #[serde(default)]
    pub grant: ProvisionGrant,
}

/// Params of `RemoteLibrary.pollEvents`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventPollParams {
    /// The host calls `ackEvents` with every user it passes on, so the guest
    /// keeps returning a user until it is acknowledged. False from hosts that
    /// predate `ackEvents`: the guest then treats a returned user as delivered.
    #[serde(default)]
    pub ack_follows: bool,
}

/// Params of `RemoteLibrary.ackEvents`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventAckParams {
    /// `ExternalUser.externalUserId` of each user the host passed on.
    #[serde(default)]
    pub external_user_ids: Vec<String>,
}

/// One batch of one signal, handed to an `ObservabilityDestination`
/// handler.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityBatch {
    /// Which signal the body carries; matches the handler called.
    #[serde(default)]
    pub signal: ObservabilitySignal,
    /// How the body is encoded: the plugin's `\[observability\] encoding`.
    #[serde(default)]
    pub encoding: ObservabilityEncoding,
    /// One OTLP export request (`ExportLogsServiceRequest`,
    /// `ExportTraceServiceRequest` or `ExportMetricsServiceRequest`) in
    /// `encoding`, already redacted. At most `maxObservabilityBatchBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub body: Vec<u8>,
    /// Log records, spans or metric data points in `body`.
    #[serde(default)]
    pub record_count: u32,
    /// Which send of this batch this is: 1 for the first, higher on a retry.
    #[serde(default)]
    pub attempt: u32,
    /// Records of this signal the host dropped for this destination since its
    /// previous batch (buffer full, record too large, batch given up); zero
    /// when none.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_records: Option<u64>,
    /// Temporality of the sums and histograms in a metrics batch; `cumulative`
    /// for logs and traces.
    #[serde(default)]
    pub temporality: MetricsTemporality,
    /// Time of the batch's oldest record (a log's time, a span's start, a
    /// data point's time), in nanoseconds since the Unix epoch.
    #[serde(default)]
    pub first_time_unix_nano: u64,
    /// Time of the batch's newest record, in nanoseconds since the Unix epoch.
    #[serde(default)]
    pub last_time_unix_nano: u64,
}

/// Some records of a batch were refused for good (OTLP partial success).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityPartial {
    /// Records the platform refused.
    #[serde(default)]
    pub rejected_records: u64,
    /// The platform's reason, at most `maxObservabilityMessageBytes`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The platform asked for the batch again later.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityRetry {
    /// How long to wait first, in milliseconds (an HTTP `Retry-After`); zero
    /// when the platform did not say, and the host backs off on its own. At
    /// most `maxObservabilityRetryAfterMs`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u32>,
    /// Why, at most `maxObservabilityMessageBytes`.
    /// `None` when absent (wire zero value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What became of one batch.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ObservabilityOutcome {
    /// The platform took every record.
    #[default]
    Ok,
    /// The platform took the batch but refused some records; never retried.
    Partial(ObservabilityPartial),
    /// The batch was not taken and may succeed later (OTLP 408, 429, 502,
    /// 503, 504 or a network failure).
    Retry(ObservabilityRetry),
    /// The batch was refused for good; the reason, at most
    /// `maxObservabilityMessageBytes`.
    Failed(String),
}

/// One read-only query of a local store's logs, spans and metrics.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityQuery {
    /// One SQL `SELECT` (or `WITH ... SELECT`) over the `logs`, `spans` and
    /// `metrics` tables, at most `maxObservabilityQuerySqlBytes`.
    #[serde(default)]
    pub sql: String,
    /// Oldest record time the query reads, in nanoseconds since the Unix
    /// epoch; the store skips files wholly older.
    #[serde(default)]
    pub start_time_unix_nano: u64,
    /// Record time the query reads up to (exclusive), in nanoseconds since the
    /// Unix epoch; the store skips files wholly newer.
    #[serde(default)]
    pub end_time_unix_nano: u64,
    /// Most rows to answer, 1 to `maxObservabilityQueryRows`.
    #[serde(default)]
    pub max_rows: u32,
}

/// The rows a query answered.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityRows {
    /// Column names in result order, at most `maxObservabilityQueryColumns`.
    #[serde(default)]
    pub columns: Vec<String>,
    /// The rows as one UTF-8 JSON array of arrays, one value per column (a
    /// string, number, boolean or null), at most
    /// `maxObservabilityQueryReplyBytes`.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub rows: Vec<u8>,
    /// Whether rows were left out (more matched than `maxRows`, or the rows
    /// did not fit `maxObservabilityQueryReplyBytes`).
    #[serde(default)]
    pub truncated: bool,
}

/// Encode a [`EventConsumerSpec`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_event_consumer_spec(
    mut b: plugin_capnp::event_consumer_spec::Builder<'_>,
    v: &EventConsumerSpec,
) -> capnp::Result<()> {
    b.set_event_type(&v.event_type);
    {
        let mut items = b
            .reborrow()
            .init_schema_versions(list_len(v.schema_versions.len())?);
        for (i, item) in v.schema_versions.iter().enumerate() {
            items.set(list_len(i)?, *item);
        }
    }
    b.set_supports_suspend(v.supports_suspend);
    Ok(())
}

/// Decode a [`EventConsumerSpec`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_event_consumer_spec(
    r: plugin_capnp::event_consumer_spec::Reader<'_>,
) -> capnp::Result<EventConsumerSpec> {
    Ok(EventConsumerSpec {
        event_type: r.get_event_type()?.to_string()?,
        schema_versions: r.get_schema_versions()?.iter().collect::<Vec<_>>(),
        supports_suspend: r.get_supports_suspend(),
    })
}

/// Encode a [`PluginCapabilities`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_plugin_capabilities(
    mut b: plugin_capnp::plugin_capabilities::Builder<'_>,
    v: &PluginCapabilities,
) -> capnp::Result<()> {
    {
        let mut items = b
            .reborrow()
            .init_entrypoints(list_len(v.entrypoints.len())?);
        for (i, item) in v.entrypoints.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    {
        let mut items = b.reborrow().init_consumes(list_len(v.consumes.len())?);
        for (i, item) in v.consumes.iter().enumerate() {
            write_event_consumer_spec(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_produces(list_len(v.produces.len())?);
        for (i, item) in v.produces.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_jobs(list_len(v.jobs.len())?);
        for (i, item) in v.jobs.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_databases(list_len(v.databases.len())?);
        for (i, item) in v.databases.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_bindings(list_len(v.bindings.len())?);
        for (i, item) in v.bindings.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_queue_consumers(list_len(v.queue_consumers.len())?);
        for (i, item) in v.queue_consumers.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_queue_producers(list_len(v.queue_producers.len())?);
        for (i, item) in v.queue_producers.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_crons(list_len(v.crons.len())?);
        for (i, item) in v.crons.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    b.set_sockets(v.sockets);
    b.set_webhooks(v.webhooks);
    Ok(())
}

/// Decode a [`PluginCapabilities`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_plugin_capabilities(
    r: plugin_capnp::plugin_capabilities::Reader<'_>,
) -> capnp::Result<PluginCapabilities> {
    Ok(PluginCapabilities {
        entrypoints: r
            .get_entrypoints()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
        consumes: r
            .get_consumes()?
            .iter()
            .map(|item| read_event_consumer_spec(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        produces: read_text_list(r.get_produces()?)?,
        jobs: read_text_list(r.get_jobs()?)?,
        databases: read_text_list(r.get_databases()?)?,
        bindings: read_text_list(r.get_bindings()?)?,
        queue_consumers: read_text_list(r.get_queue_consumers()?)?,
        queue_producers: read_text_list(r.get_queue_producers()?)?,
        crons: read_text_list(r.get_crons()?)?,
        sockets: r.get_sockets(),
        webhooks: r.get_webhooks(),
    })
}

/// Encode a [`CatalogCapabilities`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_catalog_capabilities(
    mut b: plugin_capnp::catalog_capabilities::Builder<'_>,
    v: &CatalogCapabilities,
) -> capnp::Result<()> {
    b.set_detail_by_isbn(v.detail_by_isbn);
    b.set_price_by_isbn(v.price_by_isbn);
    b.set_price_by_asin(v.price_by_asin);
    b.set_detail_by_product_id(v.detail_by_product_id);
    b.set_quality_offers(v.quality_offers);
    b.set_series_listing(v.series_listing);
    b.set_contributor_listing(v.contributor_listing);
    b.set_related_listing(v.related_listing);
    b.set_feeds(v.feeds);
    Ok(())
}

/// Decode a [`CatalogCapabilities`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_catalog_capabilities(
    r: plugin_capnp::catalog_capabilities::Reader<'_>,
) -> capnp::Result<CatalogCapabilities> {
    Ok(CatalogCapabilities {
        detail_by_isbn: r.get_detail_by_isbn(),
        price_by_isbn: r.get_price_by_isbn(),
        price_by_asin: r.get_price_by_asin(),
        detail_by_product_id: r.get_detail_by_product_id(),
        quality_offers: r.get_quality_offers(),
        series_listing: r.get_series_listing(),
        contributor_listing: r.get_contributor_listing(),
        related_listing: r.get_related_listing(),
        feeds: r.get_feeds(),
    })
}

/// Encode a [`Brand`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_brand(mut b: plugin_capnp::brand::Builder<'_>, v: &Brand) -> capnp::Result<()> {
    b.set_id(&v.id);
    b.set_name(&v.name);
    b.set_bg(&v.bg);
    b.set_fg(&v.fg);
    b.set_accent(&v.accent);
    if let Some(value) = &v.icon_url {
        b.set_icon_url(value);
    }
    Ok(())
}

/// Decode a [`Brand`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_brand(r: plugin_capnp::brand::Reader<'_>) -> capnp::Result<Brand> {
    Ok(Brand {
        id: r.get_id()?.to_string()?,
        name: r.get_name()?.to_string()?,
        bg: r.get_bg()?.to_string()?,
        fg: r.get_fg()?.to_string()?,
        accent: r.get_accent()?.to_string()?,
        icon_url: opt_text(r.get_icon_url()?)?,
    })
}

/// Encode a [`ConfigOption`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_config_option(
    mut b: plugin_capnp::config_option::Builder<'_>,
    v: &ConfigOption,
) -> capnp::Result<()> {
    b.set_key(&v.key);
    b.set_label(&v.label);
    {
        let mut items = b.reborrow().init_values(list_len(v.values.len())?);
        for (i, item) in v.values.iter().enumerate() {
            write_config_option_value(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`ConfigOption`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_config_option(
    r: plugin_capnp::config_option::Reader<'_>,
) -> capnp::Result<ConfigOption> {
    Ok(ConfigOption {
        key: r.get_key()?.to_string()?,
        label: r.get_label()?.to_string()?,
        values: r
            .get_values()?
            .iter()
            .map(|item| read_config_option_value(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`ConfigOptionValue`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_config_option_value(
    mut b: plugin_capnp::config_option_value::Builder<'_>,
    v: &ConfigOptionValue,
) -> capnp::Result<()> {
    b.set_id(&v.id);
    b.set_label(&v.label);
    Ok(())
}

/// Decode a [`ConfigOptionValue`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_config_option_value(
    r: plugin_capnp::config_option_value::Reader<'_>,
) -> capnp::Result<ConfigOptionValue> {
    Ok(ConfigOptionValue {
        id: r.get_id()?.to_string()?,
        label: r.get_label()?.to_string()?,
    })
}

/// Encode a [`CliSchema`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_cli_schema(
    mut b: plugin_capnp::cli_schema::Builder<'_>,
    v: &CliSchema,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_commands(list_len(v.commands.len())?);
        for (i, item) in v.commands.iter().enumerate() {
            write_cli_command_spec(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`CliSchema`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_cli_schema(r: plugin_capnp::cli_schema::Reader<'_>) -> capnp::Result<CliSchema> {
    Ok(CliSchema {
        commands: r
            .get_commands()?
            .iter()
            .map(|item| read_cli_command_spec(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`CliCommandSpec`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_cli_command_spec(
    mut b: plugin_capnp::cli_command_spec::Builder<'_>,
    v: &CliCommandSpec,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    if let Some(value) = &v.about {
        b.set_about(value);
    }
    {
        let mut items = b.reborrow().init_args(list_len(v.args.len())?);
        for (i, item) in v.args.iter().enumerate() {
            write_cli_arg_spec(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`CliCommandSpec`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_cli_command_spec(
    r: plugin_capnp::cli_command_spec::Reader<'_>,
) -> capnp::Result<CliCommandSpec> {
    Ok(CliCommandSpec {
        name: r.get_name()?.to_string()?,
        about: opt_text(r.get_about()?)?,
        args: r
            .get_args()?
            .iter()
            .map(|item| read_cli_arg_spec(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`CliArgSpec`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_cli_arg_spec(
    mut b: plugin_capnp::cli_arg_spec::Builder<'_>,
    v: &CliArgSpec,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    if let Some(value) = &v.long {
        b.set_long(value);
    }
    if let Some(value) = &v.short {
        b.set_short(value);
    }
    b.set_kind(v.kind.into());
    b.set_required(v.required);
    if let Some(value) = &v.default {
        b.set_default(value);
    }
    if let Some(value) = &v.about {
        b.set_about(value);
    }
    b.set_positional(v.positional);
    Ok(())
}

/// Decode a [`CliArgSpec`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_cli_arg_spec(r: plugin_capnp::cli_arg_spec::Reader<'_>) -> capnp::Result<CliArgSpec> {
    Ok(CliArgSpec {
        name: r.get_name()?.to_string()?,
        long: opt_text(r.get_long()?)?,
        short: opt_text(r.get_short()?)?,
        kind: r.get_kind()?.into(),
        required: r.get_required(),
        default: opt_text(r.get_default()?)?,
        about: opt_text(r.get_about()?)?,
        positional: r.get_positional(),
    })
}

/// Encode a [`CliArg`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_cli_arg(mut b: plugin_capnp::cli_arg::Builder<'_>, v: &CliArg) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_value(&v.value);
    Ok(())
}

/// Decode a [`CliArg`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_cli_arg(r: plugin_capnp::cli_arg::Reader<'_>) -> capnp::Result<CliArg> {
    Ok(CliArg {
        name: r.get_name()?.to_string()?,
        value: r.get_value()?.to_string()?,
    })
}

/// Encode a [`CliInvokeParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_cli_invoke_params(
    mut b: plugin_capnp::cli_invoke_params::Builder<'_>,
    v: &CliInvokeParams,
) -> capnp::Result<()> {
    b.set_command(&v.command);
    {
        let mut items = b.reborrow().init_args(list_len(v.args.len())?);
        for (i, item) in v.args.iter().enumerate() {
            write_cli_arg(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`CliInvokeParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_cli_invoke_params(
    r: plugin_capnp::cli_invoke_params::Reader<'_>,
) -> capnp::Result<CliInvokeParams> {
    Ok(CliInvokeParams {
        command: r.get_command()?.to_string()?,
        args: r
            .get_args()?
            .iter()
            .map(|item| read_cli_arg(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`CliInvokeResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_cli_invoke_result(
    mut b: plugin_capnp::cli_invoke_result::Builder<'_>,
    v: &CliInvokeResult,
) -> capnp::Result<()> {
    b.set_exit_code(v.exit_code);
    b.set_stdout(&v.stdout);
    b.set_stderr(&v.stderr);
    crate::rpc::write_extensible_config(b.reborrow().init_payload(), &v.payload);
    Ok(())
}

/// Decode a [`CliInvokeResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_cli_invoke_result(
    r: plugin_capnp::cli_invoke_result::Reader<'_>,
) -> capnp::Result<CliInvokeResult> {
    Ok(CliInvokeResult {
        exit_code: r.get_exit_code(),
        stdout: r.get_stdout()?.to_string()?,
        stderr: r.get_stderr()?.to_string()?,
        payload: crate::rpc::read_extensible_config(r.get_payload()?),
    })
}

/// Encode a `CliSchemaReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_cli_schema_reply(
    b: plugin_capnp::cli_schema_reply::Builder<'_>,
    v: &Result<CliSchema, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_cli_schema(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `CliSchemaReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_cli_schema_reply(
    r: plugin_capnp::cli_schema_reply::Reader<'_>,
) -> capnp::Result<Result<CliSchema, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::cli_schema_reply::Ok(ok) => Ok(Ok(read_cli_schema(ok?)?)),
        plugin_capnp::cli_schema_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a `CliInvokeReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_cli_invoke_reply(
    b: plugin_capnp::cli_invoke_reply::Builder<'_>,
    v: &Result<CliInvokeResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_cli_invoke_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `CliInvokeReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_cli_invoke_reply(
    r: plugin_capnp::cli_invoke_reply::Reader<'_>,
) -> capnp::Result<Result<CliInvokeResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::cli_invoke_reply::Ok(ok) => Ok(Ok(read_cli_invoke_result(ok?)?)),
        plugin_capnp::cli_invoke_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`DatabaseAdapterConfig`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_database_adapter_config(
    mut b: plugin_capnp::database_adapter_config::Builder<'_>,
    v: &DatabaseAdapterConfig,
) -> capnp::Result<()> {
    b.set_plugin_data_dir(&v.plugin_data_dir);
    crate::rpc::write_extensible_config(b.reborrow().init_settings(), &v.settings);
    if let Some(value) = &v.binding {
        b.set_binding(value);
    }
    if let Some(value) = &v.instance_id {
        b.set_instance_id(value);
    }
    b.set_open_existing(v.open_existing);
    Ok(())
}

/// Decode a [`DatabaseAdapterConfig`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_database_adapter_config(
    r: plugin_capnp::database_adapter_config::Reader<'_>,
) -> capnp::Result<DatabaseAdapterConfig> {
    Ok(DatabaseAdapterConfig {
        plugin_data_dir: r.get_plugin_data_dir()?.to_string()?,
        settings: crate::rpc::read_extensible_config(r.get_settings()?),
        binding: opt_text(r.get_binding()?)?,
        instance_id: opt_text(r.get_instance_id()?)?,
        open_existing: r.get_open_existing(),
    })
}

/// Encode a [`DiagnoseResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_diagnose_result(
    mut b: plugin_capnp::diagnose_result::Builder<'_>,
    v: &DiagnoseResult,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_lines(list_len(v.lines.len())?);
        for (i, item) in v.lines.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`DiagnoseResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_diagnose_result(
    r: plugin_capnp::diagnose_result::Reader<'_>,
) -> capnp::Result<DiagnoseResult> {
    Ok(DiagnoseResult {
        lines: read_text_list(r.get_lines()?)?,
    })
}

/// Encode a `DiagnoseReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_diagnose_reply(
    b: plugin_capnp::diagnose_reply::Builder<'_>,
    v: &Result<DiagnoseResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_diagnose_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `DiagnoseReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_diagnose_reply(
    r: plugin_capnp::diagnose_reply::Reader<'_>,
) -> capnp::Result<Result<DiagnoseResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::diagnose_reply::Ok(ok) => Ok(Ok(read_diagnose_result(ok?)?)),
        plugin_capnp::diagnose_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`SourceAccount`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_source_account(
    mut b: plugin_capnp::source_account::Builder<'_>,
    v: &SourceAccount,
) -> capnp::Result<()> {
    b.set_account_id(&v.account_id);
    b.set_source(&v.source);
    b.set_marketplace(&v.marketplace);
    if let Some(value) = &v.label {
        b.set_label(value);
    }
    b.set_scan_enabled(v.scan_enabled);
    Ok(())
}

/// Decode a [`SourceAccount`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_source_account(
    r: plugin_capnp::source_account::Reader<'_>,
) -> capnp::Result<SourceAccount> {
    Ok(SourceAccount {
        account_id: r.get_account_id()?.to_string()?,
        source: r.get_source()?.to_string()?,
        marketplace: r.get_marketplace()?.to_string()?,
        label: opt_text(r.get_label()?)?,
        scan_enabled: r.get_scan_enabled(),
    })
}

/// Encode a [`LoginParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_login_params(
    mut b: plugin_capnp::login_params::Builder<'_>,
    v: &LoginParams,
) -> capnp::Result<()> {
    b.set_plugin_data_dir(&v.plugin_data_dir);
    b.set_marketplace(&v.marketplace);
    if let Some(value) = &v.label {
        b.set_label(value);
    }
    if let Some(value) = &v.email {
        b.set_email(value);
    }
    if let Some(value) = &v.password {
        b.set_password(value);
    }
    b.set_force(v.force);
    if let Some(value) = &v.callback_bind {
        b.set_callback_bind(value);
    }
    if let Some(value) = &v.callback_ipc {
        b.set_callback_ipc(value);
    }
    if let Some(value) = &v.callback_public_base {
        b.set_callback_public_base(value);
    }
    b.set_external(v.external);
    if let Some(value) = &v.response_url {
        b.set_response_url(value);
    }
    b.set_show_qr(v.show_qr);
    if let Some(value) = v.timeout_secs {
        b.set_timeout_secs(value);
    }
    crate::rpc::write_extensible_config(b.reborrow().init_extra(), &v.extra);
    write_sign_in_offer(b.reborrow().init_sign_in(), &v.sign_in)?;
    Ok(())
}

/// Decode a [`LoginParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_login_params(r: plugin_capnp::login_params::Reader<'_>) -> capnp::Result<LoginParams> {
    Ok(LoginParams {
        plugin_data_dir: r.get_plugin_data_dir()?.to_string()?,
        marketplace: r.get_marketplace()?.to_string()?,
        label: opt_text(r.get_label()?)?,
        email: opt_text(r.get_email()?)?,
        password: opt_text(r.get_password()?)?,
        force: r.get_force(),
        callback_bind: opt_text(r.get_callback_bind()?)?,
        callback_ipc: opt_text(r.get_callback_ipc()?)?,
        callback_public_base: opt_text(r.get_callback_public_base()?)?,
        external: r.get_external(),
        response_url: opt_text(r.get_response_url()?)?,
        show_qr: r.get_show_qr(),
        timeout_secs: opt_num(r.get_timeout_secs()),
        extra: crate::rpc::read_extensible_config(r.get_extra()?),
        sign_in: read_sign_in_offer(r.get_sign_in()?)?,
    })
}

/// Encode a [`SignInOffer`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_sign_in_offer(
    mut b: plugin_capnp::sign_in_offer::Builder<'_>,
    v: &SignInOffer,
) -> capnp::Result<()> {
    b.set_path(&v.path);
    if let Some(value) = &v.origin {
        b.set_origin(value);
    }
    Ok(())
}

/// Decode a [`SignInOffer`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_sign_in_offer(
    r: plugin_capnp::sign_in_offer::Reader<'_>,
) -> capnp::Result<SignInOffer> {
    Ok(SignInOffer {
        path: r.get_path()?.to_string()?,
        origin: opt_text(r.get_origin()?)?,
    })
}

/// Encode a [`SignInRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_sign_in_request(
    mut b: plugin_capnp::sign_in_request::Builder<'_>,
    v: &SignInRequest,
) -> capnp::Result<()> {
    b.set_session_id(&v.session_id);
    b.set_method(&v.method);
    b.set_target(&v.target);
    {
        let mut items = b.reborrow().init_headers(list_len(v.headers.len())?);
        for (i, item) in v.headers.iter().enumerate() {
            write_origin_header(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_body(&v.body);
    Ok(())
}

/// Decode a [`SignInRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_sign_in_request(
    r: plugin_capnp::sign_in_request::Reader<'_>,
) -> capnp::Result<SignInRequest> {
    Ok(SignInRequest {
        session_id: r.get_session_id()?.to_string()?,
        method: r.get_method()?.to_string()?,
        target: r.get_target()?.to_string()?,
        headers: r
            .get_headers()?
            .iter()
            .map(|item| read_origin_header(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        body: r.get_body()?.to_vec(),
    })
}

/// Encode a [`SignInResponse`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_sign_in_response(
    mut b: plugin_capnp::sign_in_response::Builder<'_>,
    v: &SignInResponse,
) -> capnp::Result<()> {
    b.set_status(v.status);
    {
        let mut items = b.reborrow().init_headers(list_len(v.headers.len())?);
        for (i, item) in v.headers.iter().enumerate() {
            write_origin_header(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_body(&v.body);
    Ok(())
}

/// Decode a [`SignInResponse`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_sign_in_response(
    r: plugin_capnp::sign_in_response::Reader<'_>,
) -> capnp::Result<SignInResponse> {
    Ok(SignInResponse {
        status: r.get_status(),
        headers: r
            .get_headers()?
            .iter()
            .map(|item| read_origin_header(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        body: r.get_body()?.to_vec(),
    })
}

/// Encode a `SignInResponseReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_sign_in_response_reply(
    b: plugin_capnp::sign_in_response_reply::Builder<'_>,
    v: &Result<SignInResponse, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_sign_in_response(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `SignInResponseReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_sign_in_response_reply(
    r: plugin_capnp::sign_in_response_reply::Reader<'_>,
) -> capnp::Result<Result<SignInResponse, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::sign_in_response_reply::Ok(ok) => Ok(Ok(read_sign_in_response(ok?)?)),
        plugin_capnp::sign_in_response_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`LoginResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_login_result(
    mut b: plugin_capnp::login_result::Builder<'_>,
    v: &LoginResult,
) -> capnp::Result<()> {
    write_source_account(b.reborrow().init_account(), &v.account)?;
    if let Some(value) = &v.credentials {
        b.set_credentials(value);
    }
    Ok(())
}

/// Decode a [`LoginResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_login_result(r: plugin_capnp::login_result::Reader<'_>) -> capnp::Result<LoginResult> {
    Ok(LoginResult {
        account: read_source_account(r.get_account()?)?,
        credentials: opt_data(r.get_credentials()?),
    })
}

/// Encode a [`LoginStartResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_login_start_result(
    mut b: plugin_capnp::login_start_result::Builder<'_>,
    v: &LoginStartResult,
) -> capnp::Result<()> {
    b.set_session_id(&v.session_id);
    b.set_url(&v.url);
    Ok(())
}

/// Decode a [`LoginStartResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_login_start_result(
    r: plugin_capnp::login_start_result::Reader<'_>,
) -> capnp::Result<LoginStartResult> {
    Ok(LoginStartResult {
        session_id: r.get_session_id()?.to_string()?,
        url: r.get_url()?.to_string()?,
    })
}

/// Encode a [`LoginCompleteParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_login_complete_params(
    mut b: plugin_capnp::login_complete_params::Builder<'_>,
    v: &LoginCompleteParams,
) -> capnp::Result<()> {
    b.set_session_id(&v.session_id);
    Ok(())
}

/// Decode a [`LoginCompleteParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_login_complete_params(
    r: plugin_capnp::login_complete_params::Reader<'_>,
) -> capnp::Result<LoginCompleteParams> {
    Ok(LoginCompleteParams {
        session_id: r.get_session_id()?.to_string()?,
    })
}

/// Encode a `LoginReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_login_reply(
    b: plugin_capnp::login_reply::Builder<'_>,
    v: &Result<LoginResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_login_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `LoginReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_login_reply(
    r: plugin_capnp::login_reply::Reader<'_>,
) -> capnp::Result<Result<LoginResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::login_reply::Ok(ok) => Ok(Ok(read_login_result(ok?)?)),
        plugin_capnp::login_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a `LoginStartReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_login_start_reply(
    b: plugin_capnp::login_start_reply::Builder<'_>,
    v: &Result<LoginStartResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_login_start_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `LoginStartReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_login_start_reply(
    r: plugin_capnp::login_start_reply::Reader<'_>,
) -> capnp::Result<Result<LoginStartResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::login_start_reply::Ok(ok) => Ok(Ok(read_login_start_result(ok?)?)),
        plugin_capnp::login_start_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`AccountCredential`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_account_credential(
    mut b: plugin_capnp::account_credential::Builder<'_>,
    v: &AccountCredential,
) -> capnp::Result<()> {
    b.set_account_id(&v.account_id);
    b.set_credentials(&v.credentials);
    b.set_refresh_kept_elsewhere(v.refresh_kept_elsewhere);
    Ok(())
}

/// Decode a [`AccountCredential`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_account_credential(
    r: plugin_capnp::account_credential::Reader<'_>,
) -> capnp::Result<AccountCredential> {
    Ok(AccountCredential {
        account_id: r.get_account_id()?.to_string()?,
        credentials: r.get_credentials()?.to_vec(),
        refresh_kept_elsewhere: r.get_refresh_kept_elsewhere(),
    })
}

/// Encode a [`ScanParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_scan_params(
    mut b: plugin_capnp::scan_params::Builder<'_>,
    v: &ScanParams,
) -> capnp::Result<()> {
    b.set_plugin_data_dir(&v.plugin_data_dir);
    b.set_account_id(&v.account_id);
    b.set_page_size(v.page_size);
    b.set_import_episodes(v.import_episodes);
    b.set_import_plus_titles(v.import_plus_titles);
    write_account_credential(b.reborrow().init_credential(), &v.credential)?;
    b.set_cursor(&v.cursor);
    b.set_sync_token(&v.sync_token);
    Ok(())
}

/// Decode a [`ScanParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_scan_params(r: plugin_capnp::scan_params::Reader<'_>) -> capnp::Result<ScanParams> {
    Ok(ScanParams {
        plugin_data_dir: r.get_plugin_data_dir()?.to_string()?,
        account_id: r.get_account_id()?.to_string()?,
        page_size: r.get_page_size(),
        import_episodes: r.get_import_episodes(),
        import_plus_titles: r.get_import_plus_titles(),
        credential: read_account_credential(r.get_credential()?)?,
        cursor: r.get_cursor()?.to_string()?,
        sync_token: r.get_sync_token()?.to_string()?,
    })
}

/// Encode a [`MediaSupport`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_media_support(
    mut b: plugin_capnp::media_support::Builder<'_>,
    v: &MediaSupport,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_work_kinds(list_len(v.work_kinds.len())?);
        for (i, item) in v.work_kinds.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    {
        let mut items = b.reborrow().init_lists(list_len(v.lists.len())?);
        for (i, item) in v.lists.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    {
        let mut items = b.reborrow().init_fetches(list_len(v.fetches.len())?);
        for (i, item) in v.fetches.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    Ok(())
}

/// Decode a [`MediaSupport`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_media_support(
    r: plugin_capnp::media_support::Reader<'_>,
) -> capnp::Result<MediaSupport> {
    Ok(MediaSupport {
        work_kinds: r
            .get_work_kinds()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
        lists: r
            .get_lists()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
        fetches: r
            .get_fetches()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
    })
}

/// Encode a [`Identifier`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_identifier(
    mut b: plugin_capnp::identifier::Builder<'_>,
    v: &Identifier,
) -> capnp::Result<()> {
    b.set_scheme(v.scheme.into());
    b.set_value(&v.value);
    if let Some(value) = &v.marketplace {
        b.set_marketplace(value);
    }
    Ok(())
}

/// Decode a [`Identifier`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_identifier(r: plugin_capnp::identifier::Reader<'_>) -> capnp::Result<Identifier> {
    Ok(Identifier {
        scheme: r.get_scheme()?.into(),
        value: r.get_value()?.to_string()?,
        marketplace: opt_text(r.get_marketplace()?)?,
    })
}

/// Encode a [`Credit`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_credit(mut b: plugin_capnp::credit::Builder<'_>, v: &Credit) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_role(v.role.into());
    b.set_level(v.level.into());
    if let Some(value) = &v.store_contributor_id {
        b.set_store_contributor_id(value);
    }
    Ok(())
}

/// Decode a [`Credit`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_credit(r: plugin_capnp::credit::Reader<'_>) -> capnp::Result<Credit> {
    Ok(Credit {
        name: r.get_name()?.to_string()?,
        role: r.get_role()?.into(),
        level: r.get_level()?.into(),
        store_contributor_id: opt_text(r.get_store_contributor_id()?)?,
    })
}

/// Encode a [`GenreLabelPiece`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_genre_label_piece(
    mut b: plugin_capnp::genre_label_piece::Builder<'_>,
    v: &GenreLabelPiece,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    if let Some(value) = &v.source_id {
        b.set_source_id(value);
    }
    Ok(())
}

/// Decode a [`GenreLabelPiece`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_genre_label_piece(
    r: plugin_capnp::genre_label_piece::Reader<'_>,
) -> capnp::Result<GenreLabelPiece> {
    Ok(GenreLabelPiece {
        name: r.get_name()?.to_string()?,
        source_id: opt_text(r.get_source_id()?)?,
    })
}

/// Encode a [`GenreLabel`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_genre_label(
    mut b: plugin_capnp::genre_label::Builder<'_>,
    v: &GenreLabel,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_path(list_len(v.path.len())?);
        for (i, item) in v.path.iter().enumerate() {
            write_genre_label_piece(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`GenreLabel`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_genre_label(r: plugin_capnp::genre_label::Reader<'_>) -> capnp::Result<GenreLabel> {
    Ok(GenreLabel {
        path: r
            .get_path()?
            .iter()
            .map(|item| read_genre_label_piece(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`SeriesEntry`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_series_entry(
    mut b: plugin_capnp::series_entry::Builder<'_>,
    v: &SeriesEntry,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    if let Some(value) = &v.position {
        b.set_position(value);
    }
    if let Some(value) = &v.store_series_id {
        b.set_store_series_id(value);
    }
    Ok(())
}

/// Decode a [`SeriesEntry`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_series_entry(r: plugin_capnp::series_entry::Reader<'_>) -> capnp::Result<SeriesEntry> {
    Ok(SeriesEntry {
        name: r.get_name()?.to_string()?,
        position: opt_text(r.get_position()?)?,
        store_series_id: opt_text(r.get_store_series_id()?)?,
    })
}

/// Encode a [`ScanBook`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_scan_book(
    mut b: plugin_capnp::scan_book::Builder<'_>,
    v: &ScanBook,
) -> capnp::Result<()> {
    b.set_account_id(&v.account_id);
    b.set_product_id(&v.product_id);
    b.set_title(&v.title);
    if let Some(value) = &v.marketplace {
        b.set_marketplace(value);
    }
    if let Some(value) = &v.publisher {
        b.set_publisher(value);
    }
    if let Some(value) = v.length_minutes {
        b.set_length_minutes(value);
    }
    if let Some(value) = &v.subtitle {
        b.set_subtitle(value);
    }
    b.set_work_kind(v.work_kind.into());
    b.set_expression_kind(v.expression_kind.into());
    b.set_media_kind(v.media_kind.into());
    {
        let mut items = b
            .reborrow()
            .init_identifiers(list_len(v.identifiers.len())?);
        for (i, item) in v.identifiers.iter().enumerate() {
            write_identifier(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_credits(list_len(v.credits.len())?);
        for (i, item) in v.credits.iter().enumerate() {
            write_credit(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_series_entries(list_len(v.series_entries.len())?);
        for (i, item) in v.series_entries.iter().enumerate() {
            write_series_entry(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.parent_product_id {
        b.set_parent_product_id(value);
    }
    if let Some(value) = &v.language {
        b.set_language(value);
    }
    b.set_abridgement(v.abridgement.into());
    if let Some(value) = &v.published_at {
        b.set_published_at(value);
    }
    if let Some(value) = &v.purchased_at {
        b.set_purchased_at(value);
    }
    {
        let mut items = b.reborrow().init_genres(list_len(v.genres.len())?);
        for (i, item) in v.genres.iter().enumerate() {
            write_genre_label(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_explicitness(v.explicitness.into());
    Ok(())
}

/// Decode a [`ScanBook`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_scan_book(r: plugin_capnp::scan_book::Reader<'_>) -> capnp::Result<ScanBook> {
    Ok(ScanBook {
        account_id: r.get_account_id()?.to_string()?,
        product_id: r.get_product_id()?.to_string()?,
        title: r.get_title()?.to_string()?,
        marketplace: opt_text(r.get_marketplace()?)?,
        publisher: opt_text(r.get_publisher()?)?,
        length_minutes: opt_num(r.get_length_minutes()),
        subtitle: opt_text(r.get_subtitle()?)?,
        work_kind: r.get_work_kind()?.into(),
        expression_kind: r.get_expression_kind()?.into(),
        media_kind: r.get_media_kind()?.into(),
        identifiers: r
            .get_identifiers()?
            .iter()
            .map(|item| read_identifier(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        credits: r
            .get_credits()?
            .iter()
            .map(|item| read_credit(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        series_entries: r
            .get_series_entries()?
            .iter()
            .map(|item| read_series_entry(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        parent_product_id: opt_text(r.get_parent_product_id()?)?,
        language: opt_text(r.get_language()?)?,
        abridgement: r.get_abridgement()?.into(),
        published_at: opt_text(r.get_published_at()?)?,
        purchased_at: opt_text(r.get_purchased_at()?)?,
        genres: r
            .get_genres()?
            .iter()
            .map(|item| read_genre_label(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        explicitness: r.get_explicitness()?.into(),
    })
}

/// Encode a [`ScanPage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_scan_page(
    mut b: plugin_capnp::scan_page::Builder<'_>,
    v: &ScanPage,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_books(list_len(v.books.len())?);
        for (i, item) in v.books.iter().enumerate() {
            write_scan_book(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_removed(list_len(v.removed.len())?);
        for (i, item) in v.removed.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    b.set_next_cursor(&v.next_cursor);
    b.set_sync_token(&v.sync_token);
    b.set_complete(v.complete);
    b.set_store_pages(v.store_pages);
    if let Some(value) = &v.refreshed_credentials {
        b.set_refreshed_credentials(value);
    }
    Ok(())
}

/// Decode a [`ScanPage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_scan_page(r: plugin_capnp::scan_page::Reader<'_>) -> capnp::Result<ScanPage> {
    Ok(ScanPage {
        books: r
            .get_books()?
            .iter()
            .map(|item| read_scan_book(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        removed: read_text_list(r.get_removed()?)?,
        next_cursor: r.get_next_cursor()?.to_string()?,
        sync_token: r.get_sync_token()?.to_string()?,
        complete: r.get_complete(),
        store_pages: r.get_store_pages(),
        refreshed_credentials: opt_data(r.get_refreshed_credentials()?),
    })
}

/// Encode a `ScanReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_scan_reply(
    b: plugin_capnp::scan_reply::Builder<'_>,
    v: &Result<ScanPage, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_scan_page(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `ScanReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_scan_reply(
    r: plugin_capnp::scan_reply::Reader<'_>,
) -> capnp::Result<Result<ScanPage, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::scan_reply::Ok(ok) => Ok(Ok(read_scan_page(ok?)?)),
        plugin_capnp::scan_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`FetchOptions`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_fetch_options(
    mut b: plugin_capnp::fetch_options::Builder<'_>,
    v: &FetchOptions,
) -> capnp::Result<()> {
    b.set_widevine(v.widevine);
    b.set_xhe_aac(v.xhe_aac);
    if let Some(value) = &v.widevine_cdm_path {
        b.set_widevine_cdm_path(value);
    }
    if let Some(value) = &v.widevine_cdm_provider {
        b.set_widevine_cdm_provider(value);
    }
    b.set_download_cover(v.download_cover);
    b.set_download_pdf(v.download_pdf);
    b.set_cover_size(&v.cover_size);
    b.set_chapter_layout(&v.chapter_layout);
    b.set_strip_audible_brand_audio(v.strip_audible_brand_audio);
    b.set_download_clips_bookmarks(v.download_clips_bookmarks);
    b.set_retain_aax_file(v.retain_aax_file);
    b.set_download_speed_limit_kbps(v.download_speed_limit_kbps);
    b.set_save_metadata_json(v.save_metadata_json);
    Ok(())
}

/// Decode a [`FetchOptions`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_fetch_options(
    r: plugin_capnp::fetch_options::Reader<'_>,
) -> capnp::Result<FetchOptions> {
    Ok(FetchOptions {
        widevine: r.get_widevine(),
        xhe_aac: r.get_xhe_aac(),
        widevine_cdm_path: opt_text(r.get_widevine_cdm_path()?)?,
        widevine_cdm_provider: opt_text(r.get_widevine_cdm_provider()?)?,
        download_cover: r.get_download_cover(),
        download_pdf: r.get_download_pdf(),
        cover_size: r.get_cover_size()?.to_string()?,
        chapter_layout: r.get_chapter_layout()?.to_string()?,
        strip_audible_brand_audio: r.get_strip_audible_brand_audio(),
        download_clips_bookmarks: r.get_download_clips_bookmarks(),
        retain_aax_file: r.get_retain_aax_file(),
        download_speed_limit_kbps: r.get_download_speed_limit_kbps(),
        save_metadata_json: r.get_save_metadata_json(),
    })
}

/// Encode a [`FetchTitleParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_fetch_title_params(
    mut b: plugin_capnp::fetch_title_params::Builder<'_>,
    v: &FetchTitleParams,
) -> capnp::Result<()> {
    b.set_plugin_data_dir(&v.plugin_data_dir);
    b.set_account_id(&v.account_id);
    b.set_title_id(&v.title_id);
    if let Some(value) = &v.credentials {
        b.set_credentials(value);
    }
    crate::rpc::write_extensible_config(b.reborrow().init_source_config(), &v.source_config);
    write_fetch_options(b.reborrow().init_fetch(), &v.fetch)?;
    b.set_refresh_kept_elsewhere(v.refresh_kept_elsewhere);
    {
        let mut items = b.reborrow().init_resume(list_len(v.resume.len())?);
        for (i, item) in v.resume.iter().enumerate() {
            write_fetch_resume(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`FetchTitleParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_fetch_title_params(
    r: plugin_capnp::fetch_title_params::Reader<'_>,
) -> capnp::Result<FetchTitleParams> {
    Ok(FetchTitleParams {
        plugin_data_dir: r.get_plugin_data_dir()?.to_string()?,
        account_id: r.get_account_id()?.to_string()?,
        title_id: r.get_title_id()?.to_string()?,
        credentials: opt_data(r.get_credentials()?),
        source_config: crate::rpc::read_extensible_config(r.get_source_config()?),
        fetch: read_fetch_options(r.get_fetch()?)?,
        refresh_kept_elsewhere: r.get_refresh_kept_elsewhere(),
        resume: r
            .get_resume()?
            .iter()
            .map(|item| read_fetch_resume(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`FetchResume`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_fetch_resume(
    mut b: plugin_capnp::fetch_resume::Builder<'_>,
    v: &FetchResume,
) -> capnp::Result<()> {
    b.set_key(&v.key);
    b.set_offset(v.offset);
    if let Some(value) = &v.validator {
        b.set_validator(value);
    }
    Ok(())
}

/// Decode a [`FetchResume`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_fetch_resume(r: plugin_capnp::fetch_resume::Reader<'_>) -> capnp::Result<FetchResume> {
    Ok(FetchResume {
        key: r.get_key()?.to_string()?,
        offset: r.get_offset(),
        validator: opt_text(r.get_validator()?)?,
    })
}

/// Encode a [`ChapterMarker`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_chapter_marker(
    mut b: plugin_capnp::chapter_marker::Builder<'_>,
    v: &ChapterMarker,
) -> capnp::Result<()> {
    b.set_title(&v.title);
    b.set_start_ms(v.start_ms);
    Ok(())
}

/// Decode a [`ChapterMarker`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_chapter_marker(
    r: plugin_capnp::chapter_marker::Reader<'_>,
) -> capnp::Result<ChapterMarker> {
    Ok(ChapterMarker {
        title: r.get_title()?.to_string()?,
        start_ms: r.get_start_ms(),
    })
}

/// Encode a [`SourceAccounts`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_source_accounts(
    mut b: plugin_capnp::source_accounts::Builder<'_>,
    v: &SourceAccounts,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_accounts(list_len(v.accounts.len())?);
        for (i, item) in v.accounts.iter().enumerate() {
            write_source_account(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`SourceAccounts`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_source_accounts(
    r: plugin_capnp::source_accounts::Reader<'_>,
) -> capnp::Result<SourceAccounts> {
    Ok(SourceAccounts {
        accounts: r
            .get_accounts()?
            .iter()
            .map(|item| read_source_account(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `SourceAccountsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_source_accounts_reply(
    b: plugin_capnp::source_accounts_reply::Builder<'_>,
    v: &Result<SourceAccounts, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_source_accounts(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `SourceAccountsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_source_accounts_reply(
    r: plugin_capnp::source_accounts_reply::Reader<'_>,
) -> capnp::Result<Result<SourceAccounts, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::source_accounts_reply::Ok(ok) => Ok(Ok(read_source_accounts(ok?)?)),
        plugin_capnp::source_accounts_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`SearchCatalogParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_search_catalog_params(
    mut b: plugin_capnp::search_catalog_params::Builder<'_>,
    v: &SearchCatalogParams,
) -> capnp::Result<()> {
    b.set_query(&v.query);
    b.set_region(&v.region);
    b.set_limit(v.limit);
    b.set_page(v.page);
    b.set_sort(v.sort.into());
    b.set_field(v.field.into());
    if let Some(value) = &v.language {
        b.set_language(value);
    }
    Ok(())
}

/// Decode a [`SearchCatalogParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_search_catalog_params(
    r: plugin_capnp::search_catalog_params::Reader<'_>,
) -> capnp::Result<SearchCatalogParams> {
    Ok(SearchCatalogParams {
        query: r.get_query()?.to_string()?,
        region: r.get_region()?.to_string()?,
        limit: r.get_limit(),
        page: r.get_page(),
        sort: r.get_sort()?.into(),
        field: r.get_field()?.into(),
        language: opt_text(r.get_language()?)?,
    })
}

/// Encode a [`ExpandCandidatesParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_expand_candidates_params(
    mut b: plugin_capnp::expand_candidates_params::Builder<'_>,
    v: &ExpandCandidatesParams,
) -> capnp::Result<()> {
    b.set_source(&v.source);
    b.set_product_id(&v.product_id);
    b.set_title(&v.title);
    if let Some(value) = &v.authors {
        b.set_authors(value);
    }
    if let Some(value) = &v.narrators {
        b.set_narrators(value);
    }
    if let Some(value) = &v.series {
        b.set_series(value);
    }
    if let Some(value) = &v.series_asin {
        b.set_series_asin(value);
    }
    if let Some(value) = &v.asin {
        b.set_asin(value);
    }
    if let Some(value) = &v.isbn {
        b.set_isbn(value);
    }
    b.set_region(&v.region);
    b.set_limit(v.limit);
    Ok(())
}

/// Decode a [`ExpandCandidatesParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_expand_candidates_params(
    r: plugin_capnp::expand_candidates_params::Reader<'_>,
) -> capnp::Result<ExpandCandidatesParams> {
    Ok(ExpandCandidatesParams {
        source: r.get_source()?.to_string()?,
        product_id: r.get_product_id()?.to_string()?,
        title: r.get_title()?.to_string()?,
        authors: opt_text(r.get_authors()?)?,
        narrators: opt_text(r.get_narrators()?)?,
        series: opt_text(r.get_series()?)?,
        series_asin: opt_text(r.get_series_asin()?)?,
        asin: opt_text(r.get_asin()?)?,
        isbn: opt_text(r.get_isbn()?)?,
        region: r.get_region()?.to_string()?,
        limit: r.get_limit(),
    })
}

/// Encode a [`PurchaseHintParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_purchase_hint_params(
    mut b: plugin_capnp::purchase_hint_params::Builder<'_>,
    v: &PurchaseHintParams,
) -> capnp::Result<()> {
    if let Some(value) = &v.product_id {
        b.set_product_id(value);
    }
    if let Some(value) = &v.title {
        b.set_title(value);
    }
    if let Some(value) = &v.authors {
        b.set_authors(value);
    }
    if let Some(value) = &v.asin {
        b.set_asin(value);
    }
    if let Some(value) = &v.isbn {
        b.set_isbn(value);
    }
    b.set_region(&v.region);
    b.set_with_price(v.with_price);
    b.set_lookup(v.lookup.into());
    Ok(())
}

/// Decode a [`PurchaseHintParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_purchase_hint_params(
    r: plugin_capnp::purchase_hint_params::Reader<'_>,
) -> capnp::Result<PurchaseHintParams> {
    Ok(PurchaseHintParams {
        product_id: opt_text(r.get_product_id()?)?,
        title: opt_text(r.get_title()?)?,
        authors: opt_text(r.get_authors()?)?,
        asin: opt_text(r.get_asin()?)?,
        isbn: opt_text(r.get_isbn()?)?,
        region: r.get_region()?.to_string()?,
        with_price: r.get_with_price(),
        lookup: r.get_lookup()?.into(),
    })
}

/// Encode a [`ListDealsParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_list_deals_params(
    mut b: plugin_capnp::list_deals_params::Builder<'_>,
    v: &ListDealsParams,
) -> capnp::Result<()> {
    if let Some(value) = v.limit {
        b.set_limit(value);
    }
    Ok(())
}

/// Decode a [`ListDealsParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_list_deals_params(
    r: plugin_capnp::list_deals_params::Reader<'_>,
) -> capnp::Result<ListDealsParams> {
    Ok(ListDealsParams {
        limit: opt_num(r.get_limit()),
    })
}

/// Encode a [`CatalogDetailParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_catalog_detail_params(
    mut b: plugin_capnp::catalog_detail_params::Builder<'_>,
    v: &CatalogDetailParams,
) -> capnp::Result<()> {
    b.set_product_id(&v.product_id);
    if let Some(value) = &v.isbn {
        b.set_isbn(value);
    }
    Ok(())
}

/// Decode a [`CatalogDetailParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_catalog_detail_params(
    r: plugin_capnp::catalog_detail_params::Reader<'_>,
) -> capnp::Result<CatalogDetailParams> {
    Ok(CatalogDetailParams {
        product_id: r.get_product_id()?.to_string()?,
        isbn: opt_text(r.get_isbn()?)?,
    })
}

/// Encode a [`RevokeAccountParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_revoke_account_params(
    mut b: plugin_capnp::revoke_account_params::Builder<'_>,
    v: &RevokeAccountParams,
) -> capnp::Result<()> {
    b.set_account_id(&v.account_id);
    if let Some(value) = &v.credentials {
        b.set_credentials(value);
    }
    Ok(())
}

/// Decode a [`RevokeAccountParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_revoke_account_params(
    r: plugin_capnp::revoke_account_params::Reader<'_>,
) -> capnp::Result<RevokeAccountParams> {
    Ok(RevokeAccountParams {
        account_id: r.get_account_id()?.to_string()?,
        credentials: opt_data(r.get_credentials()?),
    })
}

/// Encode a [`CatalogHit`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_catalog_hit(
    mut b: plugin_capnp::catalog_hit::Builder<'_>,
    v: &CatalogHit,
) -> capnp::Result<()> {
    b.set_product_id(&v.product_id);
    b.set_title(&v.title);
    if let Some(value) = &v.url {
        b.set_url(value);
    }
    if let Some(value) = &v.cover_url {
        b.set_cover_url(value);
    }
    b.set_origin(&v.origin);
    if let Some(value) = &v.subtitle {
        b.set_subtitle(value);
    }
    if let Some(value) = &v.description {
        b.set_description(value);
    }
    if let Some(value) = &v.publisher {
        b.set_publisher(value);
    }
    if let Some(value) = v.length_minutes {
        b.set_length_minutes(value);
    }
    if let Some(value) = &v.published_at {
        b.set_published_at(value);
    }
    {
        let mut items = b.reborrow().init_genres(list_len(v.genres.len())?);
        for (i, item) in v.genres.iter().enumerate() {
            write_genre_label(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.language {
        b.set_language(value);
    }
    if let Some(value) = v.price_cents {
        b.set_price_cents(value);
    }
    if let Some(value) = &v.currency {
        b.set_currency(value);
    }
    if let Some(value) = &v.price_label {
        b.set_price_label(value);
    }
    if let Some(value) = v.rating_overall {
        b.set_rating_overall(value);
    }
    if let Some(value) = v.rating_count {
        b.set_rating_count(value);
    }
    b.set_abridgement(v.abridgement.into());
    b.set_work_kind(v.work_kind.into());
    b.set_expression_kind(v.expression_kind.into());
    b.set_media_kind(v.media_kind.into());
    {
        let mut items = b
            .reborrow()
            .init_identifiers(list_len(v.identifiers.len())?);
        for (i, item) in v.identifiers.iter().enumerate() {
            write_identifier(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_credits(list_len(v.credits.len())?);
        for (i, item) in v.credits.iter().enumerate() {
            write_credit(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_series_entries(list_len(v.series_entries.len())?);
        for (i, item) in v.series_entries.iter().enumerate() {
            write_series_entry(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.parent_product_id {
        b.set_parent_product_id(value);
    }
    if let Some(value) = v.rank_hint {
        b.set_rank_hint(value);
    }
    b.set_explicitness(v.explicitness.into());
    if let Some(value) = &v.sample_url {
        b.set_sample_url(value);
    }
    Ok(())
}

/// Decode a [`CatalogHit`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_catalog_hit(r: plugin_capnp::catalog_hit::Reader<'_>) -> capnp::Result<CatalogHit> {
    Ok(CatalogHit {
        product_id: r.get_product_id()?.to_string()?,
        title: r.get_title()?.to_string()?,
        url: opt_text(r.get_url()?)?,
        cover_url: opt_text(r.get_cover_url()?)?,
        origin: r.get_origin()?.to_string()?,
        subtitle: opt_text(r.get_subtitle()?)?,
        description: opt_text(r.get_description()?)?,
        publisher: opt_text(r.get_publisher()?)?,
        length_minutes: opt_num(r.get_length_minutes()),
        published_at: opt_text(r.get_published_at()?)?,
        genres: r
            .get_genres()?
            .iter()
            .map(|item| read_genre_label(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        language: opt_text(r.get_language()?)?,
        price_cents: opt_num(r.get_price_cents()),
        currency: opt_text(r.get_currency()?)?,
        price_label: opt_text(r.get_price_label()?)?,
        rating_overall: opt_num(r.get_rating_overall()),
        rating_count: opt_num(r.get_rating_count()),
        abridgement: r.get_abridgement()?.into(),
        work_kind: r.get_work_kind()?.into(),
        expression_kind: r.get_expression_kind()?.into(),
        media_kind: r.get_media_kind()?.into(),
        identifiers: r
            .get_identifiers()?
            .iter()
            .map(|item| read_identifier(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        credits: r
            .get_credits()?
            .iter()
            .map(|item| read_credit(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        series_entries: r
            .get_series_entries()?
            .iter()
            .map(|item| read_series_entry(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        parent_product_id: opt_text(r.get_parent_product_id()?)?,
        rank_hint: opt_num(r.get_rank_hint()),
        explicitness: r.get_explicitness()?.into(),
        sample_url: opt_text(r.get_sample_url()?)?,
    })
}

/// Encode a [`CatalogHits`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_catalog_hits(
    mut b: plugin_capnp::catalog_hits::Builder<'_>,
    v: &CatalogHits,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_hits(list_len(v.hits.len())?);
        for (i, item) in v.hits.iter().enumerate() {
            write_catalog_hit(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`CatalogHits`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_catalog_hits(r: plugin_capnp::catalog_hits::Reader<'_>) -> capnp::Result<CatalogHits> {
    Ok(CatalogHits {
        hits: r
            .get_hits()?
            .iter()
            .map(|item| read_catalog_hit(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `CatalogHitsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_catalog_hits_reply(
    b: plugin_capnp::catalog_hits_reply::Builder<'_>,
    v: &Result<CatalogHits, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_catalog_hits(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `CatalogHitsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_catalog_hits_reply(
    r: plugin_capnp::catalog_hits_reply::Reader<'_>,
) -> capnp::Result<Result<CatalogHits, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::catalog_hits_reply::Ok(ok) => Ok(Ok(read_catalog_hits(ok?)?)),
        plugin_capnp::catalog_hits_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`CatalogDetail`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_catalog_detail(
    mut b: plugin_capnp::catalog_detail::Builder<'_>,
    v: &CatalogDetail,
) -> capnp::Result<()> {
    b.set_found(v.found);
    write_catalog_hit(b.reborrow().init_hit(), &v.hit)?;
    Ok(())
}

/// Decode a [`CatalogDetail`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_catalog_detail(
    r: plugin_capnp::catalog_detail::Reader<'_>,
) -> capnp::Result<CatalogDetail> {
    Ok(CatalogDetail {
        found: r.get_found(),
        hit: read_catalog_hit(r.get_hit()?)?,
    })
}

/// Encode a `CatalogDetailReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_catalog_detail_reply(
    b: plugin_capnp::catalog_detail_reply::Builder<'_>,
    v: &Result<CatalogDetail, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_catalog_detail(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `CatalogDetailReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_catalog_detail_reply(
    r: plugin_capnp::catalog_detail_reply::Reader<'_>,
) -> capnp::Result<Result<CatalogDetail, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::catalog_detail_reply::Ok(ok) => Ok(Ok(read_catalog_detail(ok?)?)),
        plugin_capnp::catalog_detail_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`ListSeriesParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_list_series_params(
    mut b: plugin_capnp::list_series_params::Builder<'_>,
    v: &ListSeriesParams,
) -> capnp::Result<()> {
    b.set_store_series_id(&v.store_series_id);
    if let Some(value) = &v.name {
        b.set_name(value);
    }
    b.set_region(&v.region);
    b.set_page(v.page);
    b.set_limit(v.limit);
    Ok(())
}

/// Decode a [`ListSeriesParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_list_series_params(
    r: plugin_capnp::list_series_params::Reader<'_>,
) -> capnp::Result<ListSeriesParams> {
    Ok(ListSeriesParams {
        store_series_id: r.get_store_series_id()?.to_string()?,
        name: opt_text(r.get_name()?)?,
        region: r.get_region()?.to_string()?,
        page: r.get_page(),
        limit: r.get_limit(),
    })
}

/// Encode a [`ListContributorParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_list_contributor_params(
    mut b: plugin_capnp::list_contributor_params::Builder<'_>,
    v: &ListContributorParams,
) -> capnp::Result<()> {
    b.set_store_contributor_id(&v.store_contributor_id);
    if let Some(value) = &v.name {
        b.set_name(value);
    }
    b.set_role(v.role.into());
    b.set_region(&v.region);
    b.set_page(v.page);
    b.set_limit(v.limit);
    Ok(())
}

/// Decode a [`ListContributorParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_list_contributor_params(
    r: plugin_capnp::list_contributor_params::Reader<'_>,
) -> capnp::Result<ListContributorParams> {
    Ok(ListContributorParams {
        store_contributor_id: r.get_store_contributor_id()?.to_string()?,
        name: opt_text(r.get_name()?)?,
        role: r.get_role()?.into(),
        region: r.get_region()?.to_string()?,
        page: r.get_page(),
        limit: r.get_limit(),
    })
}

/// Encode a [`EntityProfile`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_entity_profile(
    mut b: plugin_capnp::entity_profile::Builder<'_>,
    v: &EntityProfile,
) -> capnp::Result<()> {
    if let Some(value) = &v.name {
        b.set_name(value);
    }
    if let Some(value) = &v.description {
        b.set_description(value);
    }
    if let Some(value) = &v.image_url {
        b.set_image_url(value);
    }
    if let Some(value) = &v.url {
        b.set_url(value);
    }
    Ok(())
}

/// Decode a [`EntityProfile`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_entity_profile(
    r: plugin_capnp::entity_profile::Reader<'_>,
) -> capnp::Result<EntityProfile> {
    Ok(EntityProfile {
        name: opt_text(r.get_name()?)?,
        description: opt_text(r.get_description()?)?,
        image_url: opt_text(r.get_image_url()?)?,
        url: opt_text(r.get_url()?)?,
    })
}

/// Encode a [`EntityListing`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_entity_listing(
    mut b: plugin_capnp::entity_listing::Builder<'_>,
    v: &EntityListing,
) -> capnp::Result<()> {
    b.set_found(v.found);
    write_entity_profile(b.reborrow().init_profile(), &v.profile)?;
    {
        let mut items = b.reborrow().init_hits(list_len(v.hits.len())?);
        for (i, item) in v.hits.iter().enumerate() {
            write_catalog_hit(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = v.next_page {
        b.set_next_page(value);
    }
    if let Some(value) = v.total {
        b.set_total(value);
    }
    Ok(())
}

/// Decode a [`EntityListing`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_entity_listing(
    r: plugin_capnp::entity_listing::Reader<'_>,
) -> capnp::Result<EntityListing> {
    Ok(EntityListing {
        found: r.get_found(),
        profile: read_entity_profile(r.get_profile()?)?,
        hits: r
            .get_hits()?
            .iter()
            .map(|item| read_catalog_hit(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        next_page: opt_num(r.get_next_page()),
        total: opt_num(r.get_total()),
    })
}

/// Encode a `EntityListingReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_entity_listing_reply(
    b: plugin_capnp::entity_listing_reply::Builder<'_>,
    v: &Result<EntityListing, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_entity_listing(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `EntityListingReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_entity_listing_reply(
    r: plugin_capnp::entity_listing_reply::Reader<'_>,
) -> capnp::Result<Result<EntityListing, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::entity_listing_reply::Ok(ok) => Ok(Ok(read_entity_listing(ok?)?)),
        plugin_capnp::entity_listing_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`FeedAttribution`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_feed_attribution(
    mut b: plugin_capnp::feed_attribution::Builder<'_>,
    v: &FeedAttribution,
) -> capnp::Result<()> {
    b.set_label(&v.label);
    if let Some(value) = &v.url {
        b.set_url(value);
    }
    Ok(())
}

/// Decode a [`FeedAttribution`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_feed_attribution(
    r: plugin_capnp::feed_attribution::Reader<'_>,
) -> capnp::Result<FeedAttribution> {
    Ok(FeedAttribution {
        label: r.get_label()?.to_string()?,
        url: opt_text(r.get_url()?)?,
    })
}

/// Encode a [`FeedDescriptor`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_feed_descriptor(
    mut b: plugin_capnp::feed_descriptor::Builder<'_>,
    v: &FeedDescriptor,
) -> capnp::Result<()> {
    b.set_feed_id(&v.feed_id);
    b.set_title(&v.title);
    if let Some(value) = &v.subtitle {
        b.set_subtitle(value);
    }
    b.set_kind(v.kind.into());
    {
        let mut items = b.reborrow().init_regions(list_len(v.regions.len())?);
        for (i, item) in v.regions.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_languages(list_len(v.languages.len())?);
        for (i, item) in v.languages.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    if let Some(value) = v.refresh_every_hours {
        b.set_refresh_every_hours(value);
    }
    write_feed_attribution(b.reborrow().init_attribution(), &v.attribution)?;
    {
        let mut items = b
            .reborrow()
            .init_media_kinds(list_len(v.media_kinds.len())?);
        for (i, item) in v.media_kinds.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    Ok(())
}

/// Decode a [`FeedDescriptor`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_feed_descriptor(
    r: plugin_capnp::feed_descriptor::Reader<'_>,
) -> capnp::Result<FeedDescriptor> {
    Ok(FeedDescriptor {
        feed_id: r.get_feed_id()?.to_string()?,
        title: r.get_title()?.to_string()?,
        subtitle: opt_text(r.get_subtitle()?)?,
        kind: r.get_kind()?.into(),
        regions: read_text_list(r.get_regions()?)?,
        languages: read_text_list(r.get_languages()?)?,
        refresh_every_hours: opt_num(r.get_refresh_every_hours()),
        attribution: read_feed_attribution(r.get_attribution()?)?,
        media_kinds: r
            .get_media_kinds()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
    })
}

/// Encode a [`FeedList`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_feed_list(
    mut b: plugin_capnp::feed_list::Builder<'_>,
    v: &FeedList,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_feeds(list_len(v.feeds.len())?);
        for (i, item) in v.feeds.iter().enumerate() {
            write_feed_descriptor(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`FeedList`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_feed_list(r: plugin_capnp::feed_list::Reader<'_>) -> capnp::Result<FeedList> {
    Ok(FeedList {
        feeds: r
            .get_feeds()?
            .iter()
            .map(|item| read_feed_descriptor(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `FeedListReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_feed_list_reply(
    b: plugin_capnp::feed_list_reply::Builder<'_>,
    v: &Result<FeedList, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_feed_list(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `FeedListReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_feed_list_reply(
    r: plugin_capnp::feed_list_reply::Reader<'_>,
) -> capnp::Result<Result<FeedList, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::feed_list_reply::Ok(ok) => Ok(Ok(read_feed_list(ok?)?)),
        plugin_capnp::feed_list_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`ReadFeedParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_read_feed_params(
    mut b: plugin_capnp::read_feed_params::Builder<'_>,
    v: &ReadFeedParams,
) -> capnp::Result<()> {
    b.set_feed_id(&v.feed_id);
    b.set_region(&v.region);
    b.set_cursor(&v.cursor);
    b.set_limit(v.limit);
    Ok(())
}

/// Decode a [`ReadFeedParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_read_feed_params(
    r: plugin_capnp::read_feed_params::Reader<'_>,
) -> capnp::Result<ReadFeedParams> {
    Ok(ReadFeedParams {
        feed_id: r.get_feed_id()?.to_string()?,
        region: r.get_region()?.to_string()?,
        cursor: r.get_cursor()?.to_string()?,
        limit: r.get_limit(),
    })
}

/// Encode a [`FeedEntry`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_feed_entry(
    mut b: plugin_capnp::feed_entry::Builder<'_>,
    v: &FeedEntry,
) -> capnp::Result<()> {
    b.set_rank(v.rank);
    if let Some(value) = v.previous_rank {
        b.set_previous_rank(value);
    }
    if let Some(value) = v.weeks_on_list {
        b.set_weeks_on_list(value);
    }
    write_catalog_hit(b.reborrow().init_hit(), &v.hit)?;
    Ok(())
}

/// Decode a [`FeedEntry`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_feed_entry(r: plugin_capnp::feed_entry::Reader<'_>) -> capnp::Result<FeedEntry> {
    Ok(FeedEntry {
        rank: r.get_rank(),
        previous_rank: opt_num(r.get_previous_rank()),
        weeks_on_list: opt_num(r.get_weeks_on_list()),
        hit: read_catalog_hit(r.get_hit()?)?,
    })
}

/// Encode a [`FeedPage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_feed_page(
    mut b: plugin_capnp::feed_page::Builder<'_>,
    v: &FeedPage,
) -> capnp::Result<()> {
    if let Some(value) = &v.list_date {
        b.set_list_date(value);
    }
    {
        let mut items = b.reborrow().init_entries(list_len(v.entries.len())?);
        for (i, item) in v.entries.iter().enumerate() {
            write_feed_entry(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.next_cursor {
        b.set_next_cursor(value);
    }
    Ok(())
}

/// Decode a [`FeedPage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_feed_page(r: plugin_capnp::feed_page::Reader<'_>) -> capnp::Result<FeedPage> {
    Ok(FeedPage {
        list_date: opt_text(r.get_list_date()?)?,
        entries: r
            .get_entries()?
            .iter()
            .map(|item| read_feed_entry(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        next_cursor: opt_text(r.get_next_cursor()?)?,
    })
}

/// Encode a `FeedPageReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_feed_page_reply(
    b: plugin_capnp::feed_page_reply::Builder<'_>,
    v: &Result<FeedPage, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_feed_page(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `FeedPageReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_feed_page_reply(
    r: plugin_capnp::feed_page_reply::Reader<'_>,
) -> capnp::Result<Result<FeedPage, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::feed_page_reply::Ok(ok) => Ok(Ok(read_feed_page(ok?)?)),
        plugin_capnp::feed_page_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`PurchaseHint`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_purchase_hint(
    mut b: plugin_capnp::purchase_hint::Builder<'_>,
    v: &PurchaseHint,
) -> capnp::Result<()> {
    b.set_product_id(&v.product_id);
    if let Some(value) = &v.title {
        b.set_title(value);
    }
    if let Some(value) = &v.url {
        b.set_url(value);
    }
    if let Some(value) = v.price_cents {
        b.set_price_cents(value);
    }
    if let Some(value) = &v.currency {
        b.set_currency(value);
    }
    if let Some(value) = &v.price_label {
        b.set_price_label(value);
    }
    if let Some(value) = v.list_price_cents {
        b.set_list_price_cents(value);
    }
    if let Some(value) = &v.list_price_label {
        b.set_list_price_label(value);
    }
    if let Some(value) = v.member_price_cents {
        b.set_member_price_cents(value);
    }
    if let Some(value) = &v.member_price_label {
        b.set_member_price_label(value);
    }
    Ok(())
}

/// Decode a [`PurchaseHint`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_purchase_hint(
    r: plugin_capnp::purchase_hint::Reader<'_>,
) -> capnp::Result<PurchaseHint> {
    Ok(PurchaseHint {
        product_id: r.get_product_id()?.to_string()?,
        title: opt_text(r.get_title()?)?,
        url: opt_text(r.get_url()?)?,
        price_cents: opt_num(r.get_price_cents()),
        currency: opt_text(r.get_currency()?)?,
        price_label: opt_text(r.get_price_label()?)?,
        list_price_cents: opt_num(r.get_list_price_cents()),
        list_price_label: opt_text(r.get_list_price_label()?)?,
        member_price_cents: opt_num(r.get_member_price_cents()),
        member_price_label: opt_text(r.get_member_price_label()?)?,
    })
}

/// Encode a [`PurchaseHintResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_purchase_hint_result(
    mut b: plugin_capnp::purchase_hint_result::Builder<'_>,
    v: &PurchaseHintResult,
) -> capnp::Result<()> {
    b.set_found(v.found);
    write_purchase_hint(b.reborrow().init_hint(), &v.hint)?;
    {
        let mut items = b.reborrow().init_records(list_len(v.records.len())?);
        for (i, item) in v.records.iter().enumerate() {
            write_priced_record(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`PurchaseHintResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_purchase_hint_result(
    r: plugin_capnp::purchase_hint_result::Reader<'_>,
) -> capnp::Result<PurchaseHintResult> {
    Ok(PurchaseHintResult {
        found: r.get_found(),
        hint: read_purchase_hint(r.get_hint()?)?,
        records: r
            .get_records()?
            .iter()
            .map(|item| read_priced_record(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`PricedRecord`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_priced_record(
    mut b: plugin_capnp::priced_record::Builder<'_>,
    v: &PricedRecord,
) -> capnp::Result<()> {
    write_catalog_hit(b.reborrow().init_record(), &v.record)?;
    write_purchase_hint(b.reborrow().init_hint(), &v.hint)?;
    Ok(())
}

/// Decode a [`PricedRecord`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_priced_record(
    r: plugin_capnp::priced_record::Reader<'_>,
) -> capnp::Result<PricedRecord> {
    Ok(PricedRecord {
        record: read_catalog_hit(r.get_record()?)?,
        hint: read_purchase_hint(r.get_hint()?)?,
    })
}

/// Encode a `PurchaseHintReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_purchase_hint_reply(
    b: plugin_capnp::purchase_hint_reply::Builder<'_>,
    v: &Result<PurchaseHintResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_purchase_hint_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `PurchaseHintReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_purchase_hint_reply(
    r: plugin_capnp::purchase_hint_reply::Reader<'_>,
) -> capnp::Result<Result<PurchaseHintResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::purchase_hint_reply::Ok(ok) => Ok(Ok(read_purchase_hint_result(ok?)?)),
        plugin_capnp::purchase_hint_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`PurchaseHintsParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_purchase_hints_params(
    mut b: plugin_capnp::purchase_hints_params::Builder<'_>,
    v: &PurchaseHintsParams,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_queries(list_len(v.queries.len())?);
        for (i, item) in v.queries.iter().enumerate() {
            write_purchase_hint_params(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`PurchaseHintsParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_purchase_hints_params(
    r: plugin_capnp::purchase_hints_params::Reader<'_>,
) -> capnp::Result<PurchaseHintsParams> {
    Ok(PurchaseHintsParams {
        queries: r
            .get_queries()?
            .iter()
            .map(|item| read_purchase_hint_params(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`PurchaseHintsResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_purchase_hints_result(
    mut b: plugin_capnp::purchase_hints_result::Builder<'_>,
    v: &PurchaseHintsResult,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_results(list_len(v.results.len())?);
        for (i, item) in v.results.iter().enumerate() {
            write_purchase_hint_result(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`PurchaseHintsResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_purchase_hints_result(
    r: plugin_capnp::purchase_hints_result::Reader<'_>,
) -> capnp::Result<PurchaseHintsResult> {
    Ok(PurchaseHintsResult {
        results: r
            .get_results()?
            .iter()
            .map(|item| read_purchase_hint_result(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `PurchaseHintsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_purchase_hints_reply(
    b: plugin_capnp::purchase_hints_reply::Builder<'_>,
    v: &Result<PurchaseHintsResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_purchase_hints_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `PurchaseHintsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_purchase_hints_reply(
    r: plugin_capnp::purchase_hints_reply::Reader<'_>,
) -> capnp::Result<Result<PurchaseHintsResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::purchase_hints_reply::Ok(ok) => Ok(Ok(read_purchase_hints_result(ok?)?)),
        plugin_capnp::purchase_hints_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`QualityOffer`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_quality_offer(
    mut b: plugin_capnp::quality_offer::Builder<'_>,
    v: &QualityOffer,
) -> capnp::Result<()> {
    b.set_codec(v.codec.into());
    b.set_aac_profile(v.aac_profile.into());
    if let Some(value) = v.bitrate_kbps {
        b.set_bitrate_kbps(value);
    }
    if let Some(value) = v.sample_rate_hz {
        b.set_sample_rate_hz(value);
    }
    if let Some(value) = v.channels {
        b.set_channels(value);
    }
    Ok(())
}

/// Decode a [`QualityOffer`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_quality_offer(
    r: plugin_capnp::quality_offer::Reader<'_>,
) -> capnp::Result<QualityOffer> {
    Ok(QualityOffer {
        codec: r.get_codec()?.into(),
        aac_profile: r.get_aac_profile()?.into(),
        bitrate_kbps: opt_num(r.get_bitrate_kbps()),
        sample_rate_hz: opt_num(r.get_sample_rate_hz()),
        channels: opt_num(r.get_channels()),
    })
}

/// Encode a [`QualityOffersParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_quality_offers_params(
    mut b: plugin_capnp::quality_offers_params::Builder<'_>,
    v: &QualityOffersParams,
) -> capnp::Result<()> {
    b.set_account_id(&v.account_id);
    if let Some(value) = &v.credentials {
        b.set_credentials(value);
    }
    crate::rpc::write_extensible_config(b.reborrow().init_source_config(), &v.source_config);
    {
        let mut items = b.reborrow().init_title_ids(list_len(v.title_ids.len())?);
        for (i, item) in v.title_ids.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    write_fetch_options(b.reborrow().init_fetch(), &v.fetch)?;
    b.set_refresh_kept_elsewhere(v.refresh_kept_elsewhere);
    Ok(())
}

/// Decode a [`QualityOffersParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_quality_offers_params(
    r: plugin_capnp::quality_offers_params::Reader<'_>,
) -> capnp::Result<QualityOffersParams> {
    Ok(QualityOffersParams {
        account_id: r.get_account_id()?.to_string()?,
        credentials: opt_data(r.get_credentials()?),
        source_config: crate::rpc::read_extensible_config(r.get_source_config()?),
        title_ids: read_text_list(r.get_title_ids()?)?,
        fetch: read_fetch_options(r.get_fetch()?)?,
        refresh_kept_elsewhere: r.get_refresh_kept_elsewhere(),
    })
}

/// Encode a [`TitleQualityOffer`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_title_quality_offer(
    mut b: plugin_capnp::title_quality_offer::Builder<'_>,
    v: &TitleQualityOffer,
) -> capnp::Result<()> {
    b.set_found(v.found);
    write_quality_offer(b.reborrow().init_offer(), &v.offer)?;
    Ok(())
}

/// Decode a [`TitleQualityOffer`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_title_quality_offer(
    r: plugin_capnp::title_quality_offer::Reader<'_>,
) -> capnp::Result<TitleQualityOffer> {
    Ok(TitleQualityOffer {
        found: r.get_found(),
        offer: read_quality_offer(r.get_offer()?)?,
    })
}

/// Encode a [`QualityOffersResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_quality_offers_result(
    mut b: plugin_capnp::quality_offers_result::Builder<'_>,
    v: &QualityOffersResult,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_offers(list_len(v.offers.len())?);
        for (i, item) in v.offers.iter().enumerate() {
            write_title_quality_offer(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.refreshed_credentials {
        b.set_refreshed_credentials(value);
    }
    Ok(())
}

/// Decode a [`QualityOffersResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_quality_offers_result(
    r: plugin_capnp::quality_offers_result::Reader<'_>,
) -> capnp::Result<QualityOffersResult> {
    Ok(QualityOffersResult {
        offers: r
            .get_offers()?
            .iter()
            .map(|item| read_title_quality_offer(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        refreshed_credentials: opt_data(r.get_refreshed_credentials()?),
    })
}

/// Encode a `QualityOffersReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_quality_offers_reply(
    b: plugin_capnp::quality_offers_reply::Builder<'_>,
    v: &Result<QualityOffersResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_quality_offers_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `QualityOffersReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_quality_offers_reply(
    r: plugin_capnp::quality_offers_reply::Reader<'_>,
) -> capnp::Result<Result<QualityOffersResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::quality_offers_reply::Ok(ok) => Ok(Ok(read_quality_offers_result(ok?)?)),
        plugin_capnp::quality_offers_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`ScanLibraryParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_scan_library_params(
    mut b: plugin_capnp::scan_library_params::Builder<'_>,
    v: &ScanLibraryParams,
) -> capnp::Result<()> {
    b.set_force(v.force);
    Ok(())
}

/// Decode a [`ScanLibraryParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_scan_library_params(
    r: plugin_capnp::scan_library_params::Reader<'_>,
) -> capnp::Result<ScanLibraryParams> {
    Ok(ScanLibraryParams {
        force: r.get_force(),
    })
}

/// Encode a [`AuthenticateUserParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_authenticate_user_params(
    mut b: plugin_capnp::authenticate_user_params::Builder<'_>,
    v: &AuthenticateUserParams,
) -> capnp::Result<()> {
    b.set_username(&v.username);
    b.set_password(&v.password);
    Ok(())
}

/// Decode a [`AuthenticateUserParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_authenticate_user_params(
    r: plugin_capnp::authenticate_user_params::Reader<'_>,
) -> capnp::Result<AuthenticateUserParams> {
    Ok(AuthenticateUserParams {
        username: r.get_username()?.to_string()?,
        password: r.get_password()?.to_string()?,
    })
}

/// Encode a [`ExternalUser`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_external_user(
    mut b: plugin_capnp::external_user::Builder<'_>,
    v: &ExternalUser,
) -> capnp::Result<()> {
    b.set_provider(&v.provider);
    b.set_external_user_id(&v.external_user_id);
    if let Some(value) = &v.display_name {
        b.set_display_name(value);
    }
    if let Some(value) = &v.access_token {
        b.set_access_token(value);
    }
    Ok(())
}

/// Decode a [`ExternalUser`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_external_user(
    r: plugin_capnp::external_user::Reader<'_>,
) -> capnp::Result<ExternalUser> {
    Ok(ExternalUser {
        provider: r.get_provider()?.to_string()?,
        external_user_id: r.get_external_user_id()?.to_string()?,
        display_name: opt_text(r.get_display_name()?)?,
        access_token: opt_text(r.get_access_token()?)?,
    })
}

/// Encode a `ExternalUserReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_external_user_reply(
    b: plugin_capnp::external_user_reply::Builder<'_>,
    v: &Result<ExternalUser, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_external_user(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `ExternalUserReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_external_user_reply(
    r: plugin_capnp::external_user_reply::Reader<'_>,
) -> capnp::Result<Result<ExternalUser, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::external_user_reply::Ok(ok) => Ok(Ok(read_external_user(ok?)?)),
        plugin_capnp::external_user_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`EventPollResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_event_poll_result(
    mut b: plugin_capnp::event_poll_result::Builder<'_>,
    v: &EventPollResult,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_users(list_len(v.users.len())?);
        for (i, item) in v.users.iter().enumerate() {
            write_external_user(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`EventPollResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_event_poll_result(
    r: plugin_capnp::event_poll_result::Reader<'_>,
) -> capnp::Result<EventPollResult> {
    Ok(EventPollResult {
        users: r
            .get_users()?
            .iter()
            .map(|item| read_external_user(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `EventPollReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_event_poll_reply(
    b: plugin_capnp::event_poll_reply::Builder<'_>,
    v: &Result<EventPollResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_event_poll_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `EventPollReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_event_poll_reply(
    r: plugin_capnp::event_poll_reply::Reader<'_>,
) -> capnp::Result<Result<EventPollResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::event_poll_reply::Ok(ok) => Ok(Ok(read_event_poll_result(ok?)?)),
        plugin_capnp::event_poll_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`ListeningProgress`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_listening_progress(
    mut b: plugin_capnp::listening_progress::Builder<'_>,
    v: &ListeningProgress,
) -> capnp::Result<()> {
    b.set_external_user_id(&v.external_user_id);
    b.set_external_item_id(&v.external_item_id);
    if let Some(value) = v.identity_id {
        b.set_identity_id(value);
    }
    if let Some(value) = &v.title {
        b.set_title(value);
    }
    if let Some(value) = &v.authors {
        b.set_authors(value);
    }
    if let Some(value) = &v.asin {
        b.set_asin(value);
    }
    if let Some(value) = &v.isbn {
        b.set_isbn(value);
    }
    if let Some(value) = v.progress {
        b.set_progress(value);
    }
    if let Some(value) = v.current_time_seconds {
        b.set_current_time_seconds(value);
    }
    if let Some(value) = v.duration_seconds {
        b.set_duration_seconds(value);
    }
    b.set_is_finished(v.is_finished);
    if let Some(value) = v.last_listened_at_unix_ms {
        b.set_last_listened_at_unix_ms(value);
    }
    Ok(())
}

/// Decode a [`ListeningProgress`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_listening_progress(
    r: plugin_capnp::listening_progress::Reader<'_>,
) -> capnp::Result<ListeningProgress> {
    Ok(ListeningProgress {
        external_user_id: r.get_external_user_id()?.to_string()?,
        external_item_id: r.get_external_item_id()?.to_string()?,
        identity_id: opt_num(r.get_identity_id()),
        title: opt_text(r.get_title()?)?,
        authors: opt_text(r.get_authors()?)?,
        asin: opt_text(r.get_asin()?)?,
        isbn: opt_text(r.get_isbn()?)?,
        progress: opt_num(r.get_progress()),
        current_time_seconds: opt_num(r.get_current_time_seconds()),
        duration_seconds: opt_num(r.get_duration_seconds()),
        is_finished: r.get_is_finished(),
        last_listened_at_unix_ms: opt_num(r.get_last_listened_at_unix_ms()),
    })
}

/// Encode a [`SyncListeningResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_sync_listening_result(
    mut b: plugin_capnp::sync_listening_result::Builder<'_>,
    v: &SyncListeningResult,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_items(list_len(v.items.len())?);
        for (i, item) in v.items.iter().enumerate() {
            write_listening_progress(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`SyncListeningResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_sync_listening_result(
    r: plugin_capnp::sync_listening_result::Reader<'_>,
) -> capnp::Result<SyncListeningResult> {
    Ok(SyncListeningResult {
        items: r
            .get_items()?
            .iter()
            .map(|item| read_listening_progress(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `SyncListeningReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_sync_listening_reply(
    b: plugin_capnp::sync_listening_reply::Builder<'_>,
    v: &Result<SyncListeningResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_sync_listening_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `SyncListeningReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_sync_listening_reply(
    r: plugin_capnp::sync_listening_reply::Reader<'_>,
) -> capnp::Result<Result<SyncListeningResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::sync_listening_reply::Ok(ok) => Ok(Ok(read_sync_listening_result(ok?)?)),
        plugin_capnp::sync_listening_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`PluginEvent`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_plugin_event(
    mut b: plugin_capnp::plugin_event::Builder<'_>,
    v: &PluginEvent,
) -> capnp::Result<()> {
    b.set_event_type(&v.event_type);
    b.set_schema_version(v.schema_version);
    b.set_deduplication_key(&v.deduplication_key);
    b.set_payload(&v.payload);
    b.set_occurred_at_unix_ms(v.occurred_at_unix_ms);
    b.set_correlation_id(&v.correlation_id);
    b.set_causation_id(&v.causation_id);
    Ok(())
}

/// Decode a [`PluginEvent`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_plugin_event(r: plugin_capnp::plugin_event::Reader<'_>) -> capnp::Result<PluginEvent> {
    Ok(PluginEvent {
        event_type: r.get_event_type()?.to_string()?,
        schema_version: r.get_schema_version(),
        deduplication_key: r.get_deduplication_key()?.to_string()?,
        payload: r.get_payload()?.to_vec(),
        occurred_at_unix_ms: r.get_occurred_at_unix_ms(),
        correlation_id: r.get_correlation_id()?.to_string()?,
        causation_id: r.get_causation_id()?.to_string()?,
    })
}

/// Encode a [`PublishOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_publish_ok(
    mut b: plugin_capnp::publish_ok::Builder<'_>,
    v: &PublishOk,
) -> capnp::Result<()> {
    b.set_event_id(&v.event_id);
    b.set_duplicate(v.duplicate);
    Ok(())
}

/// Decode a [`PublishOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_publish_ok(r: plugin_capnp::publish_ok::Reader<'_>) -> capnp::Result<PublishOk> {
    Ok(PublishOk {
        event_id: r.get_event_id()?.to_string()?,
        duplicate: r.get_duplicate(),
    })
}

/// Encode a `PublishReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_publish_reply(
    b: plugin_capnp::publish_reply::Builder<'_>,
    v: &Result<PublishOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_publish_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `PublishReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_publish_reply(
    r: plugin_capnp::publish_reply::Reader<'_>,
) -> capnp::Result<Result<PublishOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::publish_reply::Ok(ok) => Ok(Ok(read_publish_ok(ok?)?)),
        plugin_capnp::publish_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`Invocation`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_invocation(
    mut b: plugin_capnp::invocation::Builder<'_>,
    v: &Invocation,
) -> capnp::Result<()> {
    b.set_id(&v.id);
    b.set_account_id(&v.account_id);
    b.set_deadline_unix_ms(v.deadline_unix_ms);
    b.set_correlation_id(&v.correlation_id);
    b.set_causation_id(&v.causation_id);
    b.set_purpose(v.purpose.into());
    Ok(())
}

/// Decode a [`Invocation`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_invocation(r: plugin_capnp::invocation::Reader<'_>) -> capnp::Result<Invocation> {
    Ok(Invocation {
        id: r.get_id()?.to_string()?,
        account_id: r.get_account_id()?.to_string()?,
        deadline_unix_ms: r.get_deadline_unix_ms(),
        correlation_id: r.get_correlation_id()?.to_string()?,
        causation_id: r.get_causation_id()?.to_string()?,
        purpose: r.get_purpose()?.into(),
    })
}

/// Encode a [`QueueMessage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_queue_message(
    mut b: plugin_capnp::queue_message::Builder<'_>,
    v: &QueueMessage,
) -> capnp::Result<()> {
    b.set_id(&v.id);
    b.set_timestamp_unix_ms(v.timestamp_unix_ms);
    b.set_body(&v.body);
    b.set_content_type(&v.content_type);
    b.set_attempts(v.attempts);
    b.set_source(&v.source);
    Ok(())
}

/// Decode a [`QueueMessage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_queue_message(
    r: plugin_capnp::queue_message::Reader<'_>,
) -> capnp::Result<QueueMessage> {
    Ok(QueueMessage {
        id: r.get_id()?.to_string()?,
        timestamp_unix_ms: r.get_timestamp_unix_ms(),
        body: r.get_body()?.to_vec(),
        content_type: r.get_content_type()?.to_string()?,
        attempts: r.get_attempts(),
        source: r.get_source()?.to_string()?,
    })
}

/// Encode a [`QueueBatch`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_queue_batch(
    mut b: plugin_capnp::queue_batch::Builder<'_>,
    v: &QueueBatch,
) -> capnp::Result<()> {
    b.set_queue(&v.queue);
    {
        let mut items = b.reborrow().init_messages(list_len(v.messages.len())?);
        for (i, item) in v.messages.iter().enumerate() {
            write_queue_message(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`QueueBatch`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_queue_batch(r: plugin_capnp::queue_batch::Reader<'_>) -> capnp::Result<QueueBatch> {
    Ok(QueueBatch {
        queue: r.get_queue()?.to_string()?,
        messages: r
            .get_messages()?
            .iter()
            .map(|item| read_queue_message(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`QueueRetry`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_queue_retry(
    mut b: plugin_capnp::queue_retry::Builder<'_>,
    v: &QueueRetry,
) -> capnp::Result<()> {
    b.set_delay_seconds(v.delay_seconds);
    b.set_reason(&v.reason);
    Ok(())
}

/// Decode a [`QueueRetry`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_queue_retry(r: plugin_capnp::queue_retry::Reader<'_>) -> capnp::Result<QueueRetry> {
    Ok(QueueRetry {
        delay_seconds: r.get_delay_seconds(),
        reason: r.get_reason()?.to_string()?,
    })
}

/// Encode a `QueueResult` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_queue_result(
    mut b: plugin_capnp::queue_result::Builder<'_>,
    v: &QueueResult,
) -> capnp::Result<()> {
    match v {
        QueueResult::Ack => b.set_ack(()),
        QueueResult::Retry(value) => {
            write_queue_retry(b.init_retry(), value)?;
        }
    }
    Ok(())
}

/// Decode a `QueueResult` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_queue_result(r: plugin_capnp::queue_result::Reader<'_>) -> capnp::Result<QueueResult> {
    Ok(match r.which()? {
        plugin_capnp::queue_result::Ack(()) => QueueResult::Ack,
        plugin_capnp::queue_result::Retry(value) => QueueResult::Retry(read_queue_retry(value?)?),
    })
}

/// Encode a [`QueueBatchOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_queue_batch_ok(
    mut b: plugin_capnp::queue_batch_ok::Builder<'_>,
    v: &QueueBatchOk,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_results(list_len(v.results.len())?);
        for (i, item) in v.results.iter().enumerate() {
            write_queue_result(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`QueueBatchOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_queue_batch_ok(
    r: plugin_capnp::queue_batch_ok::Reader<'_>,
) -> capnp::Result<QueueBatchOk> {
    Ok(QueueBatchOk {
        results: r
            .get_results()?
            .iter()
            .map(|item| read_queue_result(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `QueueBatchReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_queue_batch_reply(
    b: plugin_capnp::queue_batch_reply::Builder<'_>,
    v: &Result<QueueBatchOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_queue_batch_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `QueueBatchReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_queue_batch_reply(
    r: plugin_capnp::queue_batch_reply::Reader<'_>,
) -> capnp::Result<Result<QueueBatchOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::queue_batch_reply::Ok(ok) => Ok(Ok(read_queue_batch_ok(ok?)?)),
        plugin_capnp::queue_batch_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`QueueSendMessage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_queue_send_message(
    mut b: plugin_capnp::queue_send_message::Builder<'_>,
    v: &QueueSendMessage,
) -> capnp::Result<()> {
    b.set_body(&v.body);
    b.set_content_type(&v.content_type);
    b.set_delay_seconds(v.delay_seconds);
    Ok(())
}

/// Decode a [`QueueSendMessage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_queue_send_message(
    r: plugin_capnp::queue_send_message::Reader<'_>,
) -> capnp::Result<QueueSendMessage> {
    Ok(QueueSendMessage {
        body: r.get_body()?.to_vec(),
        content_type: r.get_content_type()?.to_string()?,
        delay_seconds: r.get_delay_seconds(),
    })
}

/// Encode a [`QueueSendOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_queue_send_ok(
    mut b: plugin_capnp::queue_send_ok::Builder<'_>,
    v: &QueueSendOk,
) -> capnp::Result<()> {
    {
        let mut items = b
            .reborrow()
            .init_message_ids(list_len(v.message_ids.len())?);
        for (i, item) in v.message_ids.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`QueueSendOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_queue_send_ok(
    r: plugin_capnp::queue_send_ok::Reader<'_>,
) -> capnp::Result<QueueSendOk> {
    Ok(QueueSendOk {
        message_ids: read_text_list(r.get_message_ids()?)?,
    })
}

/// Encode a `QueueSendReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_queue_send_reply(
    b: plugin_capnp::queue_send_reply::Builder<'_>,
    v: &Result<QueueSendOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_queue_send_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `QueueSendReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_queue_send_reply(
    r: plugin_capnp::queue_send_reply::Reader<'_>,
) -> capnp::Result<Result<QueueSendOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::queue_send_reply::Ok(ok) => Ok(Ok(read_queue_send_ok(ok?)?)),
        plugin_capnp::queue_send_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`KvPutOptions`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_put_options(
    mut b: plugin_capnp::kv_put_options::Builder<'_>,
    v: &KvPutOptions,
) -> capnp::Result<()> {
    b.set_expiration_unix_ms(v.expiration_unix_ms);
    b.set_expiration_ttl_seconds(v.expiration_ttl_seconds);
    b.set_metadata(&v.metadata);
    Ok(())
}

/// Decode a [`KvPutOptions`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_put_options(
    r: plugin_capnp::kv_put_options::Reader<'_>,
) -> capnp::Result<KvPutOptions> {
    Ok(KvPutOptions {
        expiration_unix_ms: r.get_expiration_unix_ms(),
        expiration_ttl_seconds: r.get_expiration_ttl_seconds(),
        metadata: r.get_metadata()?.to_string()?,
    })
}

/// Encode a [`KvGetOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_get_ok(
    mut b: plugin_capnp::kv_get_ok::Builder<'_>,
    v: &KvGetOk,
) -> capnp::Result<()> {
    b.set_found(v.found);
    b.set_value(&v.value);
    b.set_metadata(&v.metadata);
    b.set_expiration_unix_ms(v.expiration_unix_ms);
    Ok(())
}

/// Decode a [`KvGetOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_get_ok(r: plugin_capnp::kv_get_ok::Reader<'_>) -> capnp::Result<KvGetOk> {
    Ok(KvGetOk {
        found: r.get_found(),
        value: r.get_value()?.to_vec(),
        metadata: r.get_metadata()?.to_string()?,
        expiration_unix_ms: r.get_expiration_unix_ms(),
    })
}

/// Encode a `KvGetReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_kv_get_reply(
    b: plugin_capnp::kv_get_reply::Builder<'_>,
    v: &Result<KvGetOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_kv_get_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `KvGetReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_kv_get_reply(
    r: plugin_capnp::kv_get_reply::Reader<'_>,
) -> capnp::Result<Result<KvGetOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::kv_get_reply::Ok(ok) => Ok(Ok(read_kv_get_ok(ok?)?)),
        plugin_capnp::kv_get_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`KvPutOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_put_ok(
    mut b: plugin_capnp::kv_put_ok::Builder<'_>,
    v: &KvPutOk,
) -> capnp::Result<()> {
    b.set_expiration_unix_ms(v.expiration_unix_ms);
    Ok(())
}

/// Decode a [`KvPutOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_put_ok(r: plugin_capnp::kv_put_ok::Reader<'_>) -> capnp::Result<KvPutOk> {
    Ok(KvPutOk {
        expiration_unix_ms: r.get_expiration_unix_ms(),
    })
}

/// Encode a [`KvDeleteOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_delete_ok(
    mut b: plugin_capnp::kv_delete_ok::Builder<'_>,
    v: &KvDeleteOk,
) -> capnp::Result<()> {
    b.set_existed(v.existed);
    Ok(())
}

/// Decode a [`KvDeleteOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_delete_ok(r: plugin_capnp::kv_delete_ok::Reader<'_>) -> capnp::Result<KvDeleteOk> {
    Ok(KvDeleteOk {
        existed: r.get_existed(),
    })
}

/// Encode a `KvPutReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_kv_put_reply(
    b: plugin_capnp::kv_put_reply::Builder<'_>,
    v: &Result<KvPutOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_kv_put_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `KvPutReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_kv_put_reply(
    r: plugin_capnp::kv_put_reply::Reader<'_>,
) -> capnp::Result<Result<KvPutOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::kv_put_reply::Ok(ok) => Ok(Ok(read_kv_put_ok(ok?)?)),
        plugin_capnp::kv_put_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a `KvDeleteReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_kv_delete_reply(
    b: plugin_capnp::kv_delete_reply::Builder<'_>,
    v: &Result<KvDeleteOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_kv_delete_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `KvDeleteReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_kv_delete_reply(
    r: plugin_capnp::kv_delete_reply::Reader<'_>,
) -> capnp::Result<Result<KvDeleteOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::kv_delete_reply::Ok(ok) => Ok(Ok(read_kv_delete_ok(ok?)?)),
        plugin_capnp::kv_delete_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`KvListOptions`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_list_options(
    mut b: plugin_capnp::kv_list_options::Builder<'_>,
    v: &KvListOptions,
) -> capnp::Result<()> {
    b.set_prefix(&v.prefix);
    b.set_cursor(&v.cursor);
    b.set_limit(v.limit);
    Ok(())
}

/// Decode a [`KvListOptions`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_list_options(
    r: plugin_capnp::kv_list_options::Reader<'_>,
) -> capnp::Result<KvListOptions> {
    Ok(KvListOptions {
        prefix: r.get_prefix()?.to_string()?,
        cursor: r.get_cursor()?.to_string()?,
        limit: r.get_limit(),
    })
}

/// Encode a [`KvListKey`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_list_key(
    mut b: plugin_capnp::kv_list_key::Builder<'_>,
    v: &KvListKey,
) -> capnp::Result<()> {
    b.set_key(&v.key);
    b.set_metadata(&v.metadata);
    b.set_expiration_unix_ms(v.expiration_unix_ms);
    Ok(())
}

/// Decode a [`KvListKey`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_list_key(r: plugin_capnp::kv_list_key::Reader<'_>) -> capnp::Result<KvListKey> {
    Ok(KvListKey {
        key: r.get_key()?.to_string()?,
        metadata: r.get_metadata()?.to_string()?,
        expiration_unix_ms: r.get_expiration_unix_ms(),
    })
}

/// Encode a [`KvListOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_kv_list_ok(
    mut b: plugin_capnp::kv_list_ok::Builder<'_>,
    v: &KvListOk,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_keys(list_len(v.keys.len())?);
        for (i, item) in v.keys.iter().enumerate() {
            write_kv_list_key(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_list_complete(v.list_complete);
    b.set_cursor(&v.cursor);
    Ok(())
}

/// Decode a [`KvListOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_kv_list_ok(r: plugin_capnp::kv_list_ok::Reader<'_>) -> capnp::Result<KvListOk> {
    Ok(KvListOk {
        keys: r
            .get_keys()?
            .iter()
            .map(|item| read_kv_list_key(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        list_complete: r.get_list_complete(),
        cursor: r.get_cursor()?.to_string()?,
    })
}

/// Encode a `KvListReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_kv_list_reply(
    b: plugin_capnp::kv_list_reply::Builder<'_>,
    v: &Result<KvListOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_kv_list_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `KvListReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_kv_list_reply(
    r: plugin_capnp::kv_list_reply::Reader<'_>,
) -> capnp::Result<Result<KvListOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::kv_list_reply::Ok(ok) => Ok(Ok(read_kv_list_ok(ok?)?)),
        plugin_capnp::kv_list_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`ScheduledController`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_scheduled_controller(
    mut b: plugin_capnp::scheduled_controller::Builder<'_>,
    v: &ScheduledController,
) -> capnp::Result<()> {
    b.set_cron(&v.cron);
    b.set_scheduled_time(v.scheduled_time);
    b.set_fire_id(&v.fire_id);
    b.set_attempt(v.attempt);
    b.set_deadline_unix_ms(v.deadline_unix_ms);
    Ok(())
}

/// Decode a [`ScheduledController`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_scheduled_controller(
    r: plugin_capnp::scheduled_controller::Reader<'_>,
) -> capnp::Result<ScheduledController> {
    Ok(ScheduledController {
        cron: r.get_cron()?.to_string()?,
        scheduled_time: r.get_scheduled_time(),
        fire_id: r.get_fire_id()?.to_string()?,
        attempt: r.get_attempt(),
        deadline_unix_ms: r.get_deadline_unix_ms(),
    })
}

/// Encode a [`MetadataLookupParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_lookup_params(
    mut b: plugin_capnp::metadata_lookup_params::Builder<'_>,
    v: &MetadataLookupParams,
) -> capnp::Result<()> {
    {
        let mut items = b
            .reborrow()
            .init_identifiers(list_len(v.identifiers.len())?);
        for (i, item) in v.identifiers.iter().enumerate() {
            write_identifier(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.marketplace {
        b.set_marketplace(value);
    }
    if let Some(value) = v.limit {
        b.set_limit(value);
    }
    Ok(())
}

/// Decode a [`MetadataLookupParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_lookup_params(
    r: plugin_capnp::metadata_lookup_params::Reader<'_>,
) -> capnp::Result<MetadataLookupParams> {
    Ok(MetadataLookupParams {
        identifiers: r
            .get_identifiers()?
            .iter()
            .map(|item| read_identifier(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        marketplace: opt_text(r.get_marketplace()?)?,
        limit: opt_num(r.get_limit()),
    })
}

/// Encode a [`MetadataSearchParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_search_params(
    mut b: plugin_capnp::metadata_search_params::Builder<'_>,
    v: &MetadataSearchParams,
) -> capnp::Result<()> {
    b.set_title(&v.title);
    if let Some(value) = &v.author {
        b.set_author(value);
    }
    if let Some(value) = &v.language {
        b.set_language(value);
    }
    if let Some(value) = &v.marketplace {
        b.set_marketplace(value);
    }
    if let Some(value) = v.limit {
        b.set_limit(value);
    }
    Ok(())
}

/// Decode a [`MetadataSearchParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_search_params(
    r: plugin_capnp::metadata_search_params::Reader<'_>,
) -> capnp::Result<MetadataSearchParams> {
    Ok(MetadataSearchParams {
        title: r.get_title()?.to_string()?,
        author: opt_text(r.get_author()?)?,
        language: opt_text(r.get_language()?)?,
        marketplace: opt_text(r.get_marketplace()?)?,
        limit: opt_num(r.get_limit()),
    })
}

/// Encode a [`MetadataChaptersParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_chapters_params(
    mut b: plugin_capnp::metadata_chapters_params::Builder<'_>,
    v: &MetadataChaptersParams,
) -> capnp::Result<()> {
    {
        let mut items = b
            .reborrow()
            .init_identifiers(list_len(v.identifiers.len())?);
        for (i, item) in v.identifiers.iter().enumerate() {
            write_identifier(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.marketplace {
        b.set_marketplace(value);
    }
    Ok(())
}

/// Decode a [`MetadataChaptersParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_chapters_params(
    r: plugin_capnp::metadata_chapters_params::Reader<'_>,
) -> capnp::Result<MetadataChaptersParams> {
    Ok(MetadataChaptersParams {
        identifiers: r
            .get_identifiers()?
            .iter()
            .map(|item| read_identifier(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        marketplace: opt_text(r.get_marketplace()?)?,
    })
}

/// Encode a [`MetadataRecord`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_record(
    mut b: plugin_capnp::metadata_record::Builder<'_>,
    v: &MetadataRecord,
) -> capnp::Result<()> {
    b.set_title(&v.title);
    if let Some(value) = &v.subtitle {
        b.set_subtitle(value);
    }
    if let Some(value) = &v.description {
        b.set_description(value);
    }
    if let Some(value) = &v.cover_url {
        b.set_cover_url(value);
    }
    if let Some(value) = &v.url {
        b.set_url(value);
    }
    if let Some(value) = &v.publisher {
        b.set_publisher(value);
    }
    if let Some(value) = v.length_minutes {
        b.set_length_minutes(value);
    }
    if let Some(value) = &v.published_at {
        b.set_published_at(value);
    }
    {
        let mut items = b.reborrow().init_genres(list_len(v.genres.len())?);
        for (i, item) in v.genres.iter().enumerate() {
            write_genre_label(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.language {
        b.set_language(value);
    }
    b.set_abridgement(v.abridgement.into());
    b.set_work_kind(v.work_kind.into());
    b.set_expression_kind(v.expression_kind.into());
    b.set_media_kind(v.media_kind.into());
    {
        let mut items = b
            .reborrow()
            .init_identifiers(list_len(v.identifiers.len())?);
        for (i, item) in v.identifiers.iter().enumerate() {
            write_identifier(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_credits(list_len(v.credits.len())?);
        for (i, item) in v.credits.iter().enumerate() {
            write_credit(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_series_entries(list_len(v.series_entries.len())?);
        for (i, item) in v.series_entries.iter().enumerate() {
            write_series_entry(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = v.rating_overall {
        b.set_rating_overall(value);
    }
    if let Some(value) = v.rating_count {
        b.set_rating_count(value);
    }
    Ok(())
}

/// Decode a [`MetadataRecord`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_record(
    r: plugin_capnp::metadata_record::Reader<'_>,
) -> capnp::Result<MetadataRecord> {
    Ok(MetadataRecord {
        title: r.get_title()?.to_string()?,
        subtitle: opt_text(r.get_subtitle()?)?,
        description: opt_text(r.get_description()?)?,
        cover_url: opt_text(r.get_cover_url()?)?,
        url: opt_text(r.get_url()?)?,
        publisher: opt_text(r.get_publisher()?)?,
        length_minutes: opt_num(r.get_length_minutes()),
        published_at: opt_text(r.get_published_at()?)?,
        genres: r
            .get_genres()?
            .iter()
            .map(|item| read_genre_label(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        language: opt_text(r.get_language()?)?,
        abridgement: r.get_abridgement()?.into(),
        work_kind: r.get_work_kind()?.into(),
        expression_kind: r.get_expression_kind()?.into(),
        media_kind: r.get_media_kind()?.into(),
        identifiers: r
            .get_identifiers()?
            .iter()
            .map(|item| read_identifier(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        credits: r
            .get_credits()?
            .iter()
            .map(|item| read_credit(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        series_entries: r
            .get_series_entries()?
            .iter()
            .map(|item| read_series_entry(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        rating_overall: opt_num(r.get_rating_overall()),
        rating_count: opt_num(r.get_rating_count()),
    })
}

/// Encode a [`MetadataRecords`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_records(
    mut b: plugin_capnp::metadata_records::Builder<'_>,
    v: &MetadataRecords,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_records(list_len(v.records.len())?);
        for (i, item) in v.records.iter().enumerate() {
            write_metadata_record(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`MetadataRecords`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_records(
    r: plugin_capnp::metadata_records::Reader<'_>,
) -> capnp::Result<MetadataRecords> {
    Ok(MetadataRecords {
        records: r
            .get_records()?
            .iter()
            .map(|item| read_metadata_record(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `MetadataRecordsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_metadata_records_reply(
    b: plugin_capnp::metadata_records_reply::Builder<'_>,
    v: &Result<MetadataRecords, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_metadata_records(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `MetadataRecordsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_metadata_records_reply(
    r: plugin_capnp::metadata_records_reply::Reader<'_>,
) -> capnp::Result<Result<MetadataRecords, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::metadata_records_reply::Ok(ok) => Ok(Ok(read_metadata_records(ok?)?)),
        plugin_capnp::metadata_records_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`MetadataChapter`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_chapter(
    mut b: plugin_capnp::metadata_chapter::Builder<'_>,
    v: &MetadataChapter,
) -> capnp::Result<()> {
    b.set_title(&v.title);
    b.set_start_ms(v.start_ms);
    if let Some(value) = v.length_ms {
        b.set_length_ms(value);
    }
    b.set_depth(v.depth);
    Ok(())
}

/// Decode a [`MetadataChapter`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_chapter(
    r: plugin_capnp::metadata_chapter::Reader<'_>,
) -> capnp::Result<MetadataChapter> {
    Ok(MetadataChapter {
        title: r.get_title()?.to_string()?,
        start_ms: r.get_start_ms(),
        length_ms: opt_num(r.get_length_ms()),
        depth: r.get_depth(),
    })
}

/// Encode a [`MetadataChapters`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_chapters(
    mut b: plugin_capnp::metadata_chapters::Builder<'_>,
    v: &MetadataChapters,
) -> capnp::Result<()> {
    b.set_found(v.found);
    {
        let mut items = b.reborrow().init_chapters(list_len(v.chapters.len())?);
        for (i, item) in v.chapters.iter().enumerate() {
            write_metadata_chapter(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = v.brand_intro_ms {
        b.set_brand_intro_ms(value);
    }
    if let Some(value) = v.brand_outro_ms {
        b.set_brand_outro_ms(value);
    }
    if let Some(value) = v.runtime_ms {
        b.set_runtime_ms(value);
    }
    b.set_accurate(v.accurate);
    Ok(())
}

/// Decode a [`MetadataChapters`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_chapters(
    r: plugin_capnp::metadata_chapters::Reader<'_>,
) -> capnp::Result<MetadataChapters> {
    Ok(MetadataChapters {
        found: r.get_found(),
        chapters: r
            .get_chapters()?
            .iter()
            .map(|item| read_metadata_chapter(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        brand_intro_ms: opt_num(r.get_brand_intro_ms()),
        brand_outro_ms: opt_num(r.get_brand_outro_ms()),
        runtime_ms: opt_num(r.get_runtime_ms()),
        accurate: r.get_accurate(),
    })
}

/// Encode a `MetadataChaptersReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_metadata_chapters_reply(
    b: plugin_capnp::metadata_chapters_reply::Builder<'_>,
    v: &Result<MetadataChapters, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_metadata_chapters(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `MetadataChaptersReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_metadata_chapters_reply(
    r: plugin_capnp::metadata_chapters_reply::Reader<'_>,
) -> capnp::Result<Result<MetadataChapters, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::metadata_chapters_reply::Ok(ok) => Ok(Ok(read_metadata_chapters(ok?)?)),
        plugin_capnp::metadata_chapters_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`MediaDownloadParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_media_download_params(
    mut b: plugin_capnp::media_download_params::Builder<'_>,
    v: &MediaDownloadParams,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_urls(list_len(v.urls.len())?);
        for (i, item) in v.urls.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    b.set_max_bytes(v.max_bytes);
    {
        let mut items = b.reborrow().init_conditions(list_len(v.conditions.len())?);
        for (i, item) in v.conditions.iter().enumerate() {
            write_download_condition(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_media(v.media.into());
    Ok(())
}

/// Decode a [`MediaDownloadParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_media_download_params(
    r: plugin_capnp::media_download_params::Reader<'_>,
) -> capnp::Result<MediaDownloadParams> {
    Ok(MediaDownloadParams {
        urls: read_text_list(r.get_urls()?)?,
        max_bytes: r.get_max_bytes(),
        conditions: r
            .get_conditions()?
            .iter()
            .map(|item| read_download_condition(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        media: r.get_media()?.into(),
    })
}

/// Encode a [`DownloadCondition`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_download_condition(
    mut b: plugin_capnp::download_condition::Builder<'_>,
    v: &DownloadCondition,
) -> capnp::Result<()> {
    if let Some(value) = &v.if_none_match {
        b.set_if_none_match(value);
    }
    if let Some(value) = &v.if_modified_since {
        b.set_if_modified_since(value);
    }
    Ok(())
}

/// Decode a [`DownloadCondition`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_download_condition(
    r: plugin_capnp::download_condition::Reader<'_>,
) -> capnp::Result<DownloadCondition> {
    Ok(DownloadCondition {
        if_none_match: opt_text(r.get_if_none_match()?)?,
        if_modified_since: opt_text(r.get_if_modified_since()?)?,
    })
}

/// Encode a [`DownloadResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_download_result(
    mut b: plugin_capnp::download_result::Builder<'_>,
    v: &DownloadResult,
) -> capnp::Result<()> {
    b.set_url(&v.url);
    b.set_stored(v.stored);
    if let Some(value) = &v.content_type {
        b.set_content_type(value);
    }
    if let Some(value) = &v.error {
        b.set_error(value);
    }
    b.set_not_modified(v.not_modified);
    if let Some(value) = &v.etag {
        b.set_etag(value);
    }
    if let Some(value) = &v.last_modified {
        b.set_last_modified(value);
    }
    if let Some(value) = &v.cache_control {
        b.set_cache_control(value);
    }
    if let Some(value) = &v.expires {
        b.set_expires(value);
    }
    if let Some(value) = &v.date {
        b.set_date(value);
    }
    if let Some(value) = &v.age {
        b.set_age(value);
    }
    if let Some(value) = v.status {
        b.set_status(value);
    }
    Ok(())
}

/// Decode a [`DownloadResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_download_result(
    r: plugin_capnp::download_result::Reader<'_>,
) -> capnp::Result<DownloadResult> {
    Ok(DownloadResult {
        url: r.get_url()?.to_string()?,
        stored: r.get_stored(),
        content_type: opt_text(r.get_content_type()?)?,
        error: opt_text(r.get_error()?)?,
        not_modified: r.get_not_modified(),
        etag: opt_text(r.get_etag()?)?,
        last_modified: opt_text(r.get_last_modified()?)?,
        cache_control: opt_text(r.get_cache_control()?)?,
        expires: opt_text(r.get_expires()?)?,
        date: opt_text(r.get_date()?)?,
        age: opt_text(r.get_age()?)?,
        status: opt_num(r.get_status()),
    })
}

/// Encode a [`DownloadResults`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_download_results(
    mut b: plugin_capnp::download_results::Builder<'_>,
    v: &DownloadResults,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_downloads(list_len(v.downloads.len())?);
        for (i, item) in v.downloads.iter().enumerate() {
            write_download_result(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`DownloadResults`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_download_results(
    r: plugin_capnp::download_results::Reader<'_>,
) -> capnp::Result<DownloadResults> {
    Ok(DownloadResults {
        downloads: r
            .get_downloads()?
            .iter()
            .map(|item| read_download_result(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `DownloadResultsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_download_results_reply(
    b: plugin_capnp::download_results_reply::Builder<'_>,
    v: &Result<DownloadResults, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_download_results(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `DownloadResultsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_download_results_reply(
    r: plugin_capnp::download_results_reply::Reader<'_>,
) -> capnp::Result<Result<DownloadResults, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::download_results_reply::Ok(ok) => Ok(Ok(read_download_results(ok?)?)),
        plugin_capnp::download_results_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`MetadataFileRecord`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_file_record(
    mut b: plugin_capnp::metadata_file_record::Builder<'_>,
    v: &MetadataFileRecord,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_present(list_len(v.present.len())?);
        for (i, item) in v.present.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    if let Some(value) = &v.title {
        b.set_title(value);
    }
    if let Some(value) = &v.subtitle {
        b.set_subtitle(value);
    }
    if let Some(value) = &v.description {
        b.set_description(value);
    }
    if let Some(value) = &v.publisher {
        b.set_publisher(value);
    }
    if let Some(value) = &v.published_at {
        b.set_published_at(value);
    }
    if let Some(value) = &v.language {
        b.set_language(value);
    }
    {
        let mut items = b.reborrow().init_genres(list_len(v.genres.len())?);
        for (i, item) in v.genres.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_tags(list_len(v.tags.len())?);
        for (i, item) in v.tags.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    b.set_abridgement(v.abridgement.into());
    b.set_expression_kind(v.expression_kind.into());
    {
        let mut items = b
            .reborrow()
            .init_identifiers(list_len(v.identifiers.len())?);
        for (i, item) in v.identifiers.iter().enumerate() {
            write_identifier(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_credits(list_len(v.credits.len())?);
        for (i, item) in v.credits.iter().enumerate() {
            write_credit(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_credit_roles(list_len(v.credit_roles.len())?);
        for (i, item) in v.credit_roles.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_series_entries(list_len(v.series_entries.len())?);
        for (i, item) in v.series_entries.iter().enumerate() {
            write_series_entry(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_chapters(list_len(v.chapters.len())?);
        for (i, item) in v.chapters.iter().enumerate() {
            write_metadata_chapter(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = v.duration_ms {
        b.set_duration_ms(value);
    }
    b.set_explicitness(v.explicitness.into());
    Ok(())
}

/// Decode a [`MetadataFileRecord`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_file_record(
    r: plugin_capnp::metadata_file_record::Reader<'_>,
) -> capnp::Result<MetadataFileRecord> {
    Ok(MetadataFileRecord {
        present: r
            .get_present()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
        title: opt_text(r.get_title()?)?,
        subtitle: opt_text(r.get_subtitle()?)?,
        description: opt_text(r.get_description()?)?,
        publisher: opt_text(r.get_publisher()?)?,
        published_at: opt_text(r.get_published_at()?)?,
        language: opt_text(r.get_language()?)?,
        genres: read_text_list(r.get_genres()?)?,
        tags: read_text_list(r.get_tags()?)?,
        abridgement: r.get_abridgement()?.into(),
        expression_kind: r.get_expression_kind()?.into(),
        identifiers: r
            .get_identifiers()?
            .iter()
            .map(|item| read_identifier(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        credits: r
            .get_credits()?
            .iter()
            .map(|item| read_credit(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        credit_roles: r
            .get_credit_roles()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
        series_entries: r
            .get_series_entries()?
            .iter()
            .map(|item| read_series_entry(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        chapters: r
            .get_chapters()?
            .iter()
            .map(|item| read_metadata_chapter(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        duration_ms: opt_num(r.get_duration_ms()),
        explicitness: r.get_explicitness()?.into(),
    })
}

/// Encode a [`MetadataFileParseParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_file_parse_params(
    mut b: plugin_capnp::metadata_file_parse_params::Builder<'_>,
    v: &MetadataFileParseParams,
) -> capnp::Result<()> {
    b.set_dialect(&v.dialect);
    b.set_file_name(&v.file_name);
    b.set_bytes(&v.bytes);
    Ok(())
}

/// Decode a [`MetadataFileParseParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_file_parse_params(
    r: plugin_capnp::metadata_file_parse_params::Reader<'_>,
) -> capnp::Result<MetadataFileParseParams> {
    Ok(MetadataFileParseParams {
        dialect: r.get_dialect()?.to_string()?,
        file_name: r.get_file_name()?.to_string()?,
        bytes: r.get_bytes()?.to_vec(),
    })
}

/// Encode a [`MetadataFileParsed`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_file_parsed(
    mut b: plugin_capnp::metadata_file_parsed::Builder<'_>,
    v: &MetadataFileParsed,
) -> capnp::Result<()> {
    write_metadata_file_record(b.reborrow().init_record(), &v.record)?;
    Ok(())
}

/// Decode a [`MetadataFileParsed`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_file_parsed(
    r: plugin_capnp::metadata_file_parsed::Reader<'_>,
) -> capnp::Result<MetadataFileParsed> {
    Ok(MetadataFileParsed {
        record: read_metadata_file_record(r.get_record()?)?,
    })
}

/// Encode a `MetadataFileParseReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_metadata_file_parse_reply(
    b: plugin_capnp::metadata_file_parse_reply::Builder<'_>,
    v: &Result<MetadataFileParsed, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_metadata_file_parsed(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `MetadataFileParseReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_metadata_file_parse_reply(
    r: plugin_capnp::metadata_file_parse_reply::Reader<'_>,
) -> capnp::Result<Result<MetadataFileParsed, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::metadata_file_parse_reply::Ok(ok) => Ok(Ok(read_metadata_file_parsed(ok?)?)),
        plugin_capnp::metadata_file_parse_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`MetadataAudioFile`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_audio_file(
    mut b: plugin_capnp::metadata_audio_file::Builder<'_>,
    v: &MetadataAudioFile,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_duration_ms(v.duration_ms);
    Ok(())
}

/// Decode a [`MetadataAudioFile`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_audio_file(
    r: plugin_capnp::metadata_audio_file::Reader<'_>,
) -> capnp::Result<MetadataAudioFile> {
    Ok(MetadataAudioFile {
        name: r.get_name()?.to_string()?,
        duration_ms: r.get_duration_ms(),
    })
}

/// Encode a [`MetadataFileRenderParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_file_render_params(
    mut b: plugin_capnp::metadata_file_render_params::Builder<'_>,
    v: &MetadataFileRenderParams,
) -> capnp::Result<()> {
    b.set_dialect(&v.dialect);
    write_metadata_file_record(b.reborrow().init_record(), &v.record)?;
    {
        let mut items = b.reborrow().init_fields(list_len(v.fields.len())?);
        for (i, item) in v.fields.iter().enumerate() {
            items.set(list_len(i)?, (*item).into());
        }
    }
    b.set_existing(&v.existing);
    {
        let mut items = b
            .reborrow()
            .init_audio_files(list_len(v.audio_files.len())?);
        for (i, item) in v.audio_files.iter().enumerate() {
            write_metadata_audio_file(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`MetadataFileRenderParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_file_render_params(
    r: plugin_capnp::metadata_file_render_params::Reader<'_>,
) -> capnp::Result<MetadataFileRenderParams> {
    Ok(MetadataFileRenderParams {
        dialect: r.get_dialect()?.to_string()?,
        record: read_metadata_file_record(r.get_record()?)?,
        fields: r
            .get_fields()?
            .iter()
            .map(|item| item.map(Into::into))
            .collect::<Result<Vec<_>, _>>()?,
        existing: r.get_existing()?.to_vec(),
        audio_files: r
            .get_audio_files()?
            .iter()
            .map(|item| read_metadata_audio_file(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`MetadataFileRendered`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_metadata_file_rendered(
    mut b: plugin_capnp::metadata_file_rendered::Builder<'_>,
    v: &MetadataFileRendered,
) -> capnp::Result<()> {
    b.set_bytes(&v.bytes);
    Ok(())
}

/// Decode a [`MetadataFileRendered`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_metadata_file_rendered(
    r: plugin_capnp::metadata_file_rendered::Reader<'_>,
) -> capnp::Result<MetadataFileRendered> {
    Ok(MetadataFileRendered {
        bytes: r.get_bytes()?.to_vec(),
    })
}

/// Encode a `MetadataFileRenderReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_metadata_file_render_reply(
    b: plugin_capnp::metadata_file_render_reply::Builder<'_>,
    v: &Result<MetadataFileRendered, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_metadata_file_rendered(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `MetadataFileRenderReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_metadata_file_render_reply(
    r: plugin_capnp::metadata_file_render_reply::Reader<'_>,
) -> capnp::Result<Result<MetadataFileRendered, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::metadata_file_render_reply::Ok(ok) => {
            Ok(Ok(read_metadata_file_rendered(ok?)?))
        }
        plugin_capnp::metadata_file_render_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`NotificationField`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notification_field(
    mut b: plugin_capnp::notification_field::Builder<'_>,
    v: &NotificationField,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_value(&v.value);
    Ok(())
}

/// Decode a [`NotificationField`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notification_field(
    r: plugin_capnp::notification_field::Reader<'_>,
) -> capnp::Result<NotificationField> {
    Ok(NotificationField {
        name: r.get_name()?.to_string()?,
        value: r.get_value()?.to_string()?,
    })
}

/// Encode a [`NotificationMessage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notification_message(
    mut b: plugin_capnp::notification_message::Builder<'_>,
    v: &NotificationMessage,
) -> capnp::Result<()> {
    b.set_notification_id(&v.notification_id);
    b.set_notification_type(&v.notification_type);
    b.set_severity(v.severity.into());
    b.set_title(&v.title);
    b.set_text(&v.text);
    if let Some(value) = &v.markdown {
        b.set_markdown(value);
    }
    if let Some(value) = &v.html {
        b.set_html(value);
    }
    if let Some(value) = &v.link {
        b.set_link(value);
    }
    {
        let mut items = b.reborrow().init_fields(list_len(v.fields.len())?);
        for (i, item) in v.fields.iter().enumerate() {
            write_notification_field(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.group_key {
        b.set_group_key(value);
    }
    b.set_alert_action(v.alert_action.into());
    if let Some(value) = &v.alert_key {
        b.set_alert_key(value);
    }
    b.set_sensitive(v.sensitive);
    if let Some(value) = &v.library_origin {
        b.set_library_origin(value);
    }
    if let Some(value) = &v.unsubscribe_url {
        b.set_unsubscribe_url(value);
    }
    Ok(())
}

/// Decode a [`NotificationMessage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notification_message(
    r: plugin_capnp::notification_message::Reader<'_>,
) -> capnp::Result<NotificationMessage> {
    Ok(NotificationMessage {
        notification_id: r.get_notification_id()?.to_string()?,
        notification_type: r.get_notification_type()?.to_string()?,
        severity: r.get_severity()?.into(),
        title: r.get_title()?.to_string()?,
        text: r.get_text()?.to_string()?,
        markdown: opt_text(r.get_markdown()?)?,
        html: opt_text(r.get_html()?)?,
        link: opt_text(r.get_link()?)?,
        fields: r
            .get_fields()?
            .iter()
            .map(|item| read_notification_field(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        group_key: opt_text(r.get_group_key()?)?,
        alert_action: r.get_alert_action()?.into(),
        alert_key: opt_text(r.get_alert_key()?)?,
        sensitive: r.get_sensitive(),
        library_origin: opt_text(r.get_library_origin()?)?,
        unsubscribe_url: opt_text(r.get_unsubscribe_url()?)?,
    })
}

/// Encode a [`NotifyDestination`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_destination(
    mut b: plugin_capnp::notify_destination::Builder<'_>,
    v: &NotifyDestination,
) -> capnp::Result<()> {
    b.set_kind(v.kind.into());
    b.set_destination_id(&v.destination_id);
    b.set_address_json(&v.address_json);
    Ok(())
}

/// Decode a [`NotifyDestination`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_destination(
    r: plugin_capnp::notify_destination::Reader<'_>,
) -> capnp::Result<NotifyDestination> {
    Ok(NotifyDestination {
        kind: r.get_kind()?.into(),
        destination_id: r.get_destination_id()?.to_string()?,
        address_json: r.get_address_json()?.to_string()?,
    })
}

/// Encode a [`NotifySendParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_send_params(
    mut b: plugin_capnp::notify_send_params::Builder<'_>,
    v: &NotifySendParams,
) -> capnp::Result<()> {
    write_notification_message(b.reborrow().init_message(), &v.message)?;
    write_notify_destination(b.reborrow().init_destination(), &v.destination)?;
    Ok(())
}

/// Decode a [`NotifySendParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_send_params(
    r: plugin_capnp::notify_send_params::Reader<'_>,
) -> capnp::Result<NotifySendParams> {
    Ok(NotifySendParams {
        message: read_notification_message(r.get_message()?)?,
        destination: read_notify_destination(r.get_destination()?)?,
    })
}

/// Encode a [`NotifySent`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_sent(
    mut b: plugin_capnp::notify_sent::Builder<'_>,
    v: &NotifySent,
) -> capnp::Result<()> {
    if let Some(value) = &v.provider_id {
        b.set_provider_id(value);
    }
    Ok(())
}

/// Decode a [`NotifySent`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_sent(r: plugin_capnp::notify_sent::Reader<'_>) -> capnp::Result<NotifySent> {
    Ok(NotifySent {
        provider_id: opt_text(r.get_provider_id()?)?,
    })
}

/// Encode a `NotifySendReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_notify_send_reply(
    b: plugin_capnp::notify_send_reply::Builder<'_>,
    v: &Result<NotifySent, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_notify_sent(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `NotifySendReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_notify_send_reply(
    r: plugin_capnp::notify_send_reply::Reader<'_>,
) -> capnp::Result<Result<NotifySent, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::notify_send_reply::Ok(ok) => Ok(Ok(read_notify_sent(ok?)?)),
        plugin_capnp::notify_send_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`NotifyValidateParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_validate_params(
    mut b: plugin_capnp::notify_validate_params::Builder<'_>,
    v: &NotifyValidateParams,
) -> capnp::Result<()> {
    b.set_address_json(&v.address_json);
    Ok(())
}

/// Decode a [`NotifyValidateParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_validate_params(
    r: plugin_capnp::notify_validate_params::Reader<'_>,
) -> capnp::Result<NotifyValidateParams> {
    Ok(NotifyValidateParams {
        address_json: r.get_address_json()?.to_string()?,
    })
}

/// Encode a [`NotifyValidated`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_validated(
    mut b: plugin_capnp::notify_validated::Builder<'_>,
    v: &NotifyValidated,
) -> capnp::Result<()> {
    b.set_address_json(&v.address_json);
    if let Some(value) = &v.label {
        b.set_label(value);
    }
    Ok(())
}

/// Decode a [`NotifyValidated`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_validated(
    r: plugin_capnp::notify_validated::Reader<'_>,
) -> capnp::Result<NotifyValidated> {
    Ok(NotifyValidated {
        address_json: r.get_address_json()?.to_string()?,
        label: opt_text(r.get_label()?)?,
    })
}

/// Encode a `NotifyValidateReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_notify_validate_reply(
    b: plugin_capnp::notify_validate_reply::Builder<'_>,
    v: &Result<NotifyValidated, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_notify_validated(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `NotifyValidateReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_notify_validate_reply(
    r: plugin_capnp::notify_validate_reply::Reader<'_>,
) -> capnp::Result<Result<NotifyValidated, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::notify_validate_reply::Ok(ok) => Ok(Ok(read_notify_validated(ok?)?)),
        plugin_capnp::notify_validate_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`NotifyDeliverabilityParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_deliverability_params(
    mut b: plugin_capnp::notify_deliverability_params::Builder<'_>,
    v: &NotifyDeliverabilityParams,
) -> capnp::Result<()> {
    write_notification_message(b.reborrow().init_message(), &v.message)?;
    Ok(())
}

/// Decode a [`NotifyDeliverabilityParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_deliverability_params(
    r: plugin_capnp::notify_deliverability_params::Reader<'_>,
) -> capnp::Result<NotifyDeliverabilityParams> {
    Ok(NotifyDeliverabilityParams {
        message: read_notification_message(r.get_message()?)?,
    })
}

/// Encode a [`NotifyDeliverabilityCheck`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_deliverability_check(
    mut b: plugin_capnp::notify_deliverability_check::Builder<'_>,
    v: &NotifyDeliverabilityCheck,
) -> capnp::Result<()> {
    b.set_service(&v.service);
    b.set_outcome(v.outcome.into());
    b.set_summary(&v.summary);
    if let Some(value) = &v.report_url {
        b.set_report_url(value);
    }
    Ok(())
}

/// Decode a [`NotifyDeliverabilityCheck`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_deliverability_check(
    r: plugin_capnp::notify_deliverability_check::Reader<'_>,
) -> capnp::Result<NotifyDeliverabilityCheck> {
    Ok(NotifyDeliverabilityCheck {
        service: r.get_service()?.to_string()?,
        outcome: r.get_outcome()?.into(),
        summary: r.get_summary()?.to_string()?,
        report_url: opt_text(r.get_report_url()?)?,
    })
}

/// Encode a [`NotifyDeliverabilityAdvice`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_deliverability_advice(
    mut b: plugin_capnp::notify_deliverability_advice::Builder<'_>,
    v: &NotifyDeliverabilityAdvice,
) -> capnp::Result<()> {
    b.set_outcome(v.outcome.into());
    b.set_title(&v.title);
    b.set_detail(&v.detail);
    {
        let mut items = b.reborrow().init_sources(list_len(v.sources.len())?);
        for (i, item) in v.sources.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`NotifyDeliverabilityAdvice`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_deliverability_advice(
    r: plugin_capnp::notify_deliverability_advice::Reader<'_>,
) -> capnp::Result<NotifyDeliverabilityAdvice> {
    Ok(NotifyDeliverabilityAdvice {
        outcome: r.get_outcome()?.into(),
        title: r.get_title()?.to_string()?,
        detail: r.get_detail()?.to_string()?,
        sources: read_text_list(r.get_sources()?)?,
    })
}

/// Encode a [`NotifyDeliverabilityReport`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_deliverability_report(
    mut b: plugin_capnp::notify_deliverability_report::Builder<'_>,
    v: &NotifyDeliverabilityReport,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_checks(list_len(v.checks.len())?);
        for (i, item) in v.checks.iter().enumerate() {
            write_notify_deliverability_check(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_advice(list_len(v.advice.len())?);
        for (i, item) in v.advice.iter().enumerate() {
            write_notify_deliverability_advice(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`NotifyDeliverabilityReport`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_deliverability_report(
    r: plugin_capnp::notify_deliverability_report::Reader<'_>,
) -> capnp::Result<NotifyDeliverabilityReport> {
    Ok(NotifyDeliverabilityReport {
        checks: r
            .get_checks()?
            .iter()
            .map(|item| read_notify_deliverability_check(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        advice: r
            .get_advice()?
            .iter()
            .map(|item| read_notify_deliverability_advice(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `NotifyDeliverabilityReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_notify_deliverability_reply(
    b: plugin_capnp::notify_deliverability_reply::Builder<'_>,
    v: &Result<NotifyDeliverabilityReport, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_notify_deliverability_report(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `NotifyDeliverabilityReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_notify_deliverability_reply(
    r: plugin_capnp::notify_deliverability_reply::Reader<'_>,
) -> capnp::Result<Result<NotifyDeliverabilityReport, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::notify_deliverability_reply::Ok(ok) => {
            Ok(Ok(read_notify_deliverability_report(ok?)?))
        }
        plugin_capnp::notify_deliverability_reply::Err(err) => {
            Ok(Err(crate::rpc::read_error(err?)))
        }
    }
}

/// Encode a [`NotifyRaiseParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_raise_params(
    mut b: plugin_capnp::notify_raise_params::Builder<'_>,
    v: &NotifyRaiseParams,
) -> capnp::Result<()> {
    b.set_notification_type(&v.notification_type);
    {
        let mut items = b.reborrow().init_fields(list_len(v.fields.len())?);
        for (i, item) in v.fields.iter().enumerate() {
            write_notification_field(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.patron_id {
        b.set_patron_id(value);
    }
    if let Some(value) = &v.link_path {
        b.set_link_path(value);
    }
    if let Some(value) = &v.group_key {
        b.set_group_key(value);
    }
    b.set_alert_action(v.alert_action.into());
    if let Some(value) = &v.alert_key {
        b.set_alert_key(value);
    }
    Ok(())
}

/// Decode a [`NotifyRaiseParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_raise_params(
    r: plugin_capnp::notify_raise_params::Reader<'_>,
) -> capnp::Result<NotifyRaiseParams> {
    Ok(NotifyRaiseParams {
        notification_type: r.get_notification_type()?.to_string()?,
        fields: r
            .get_fields()?
            .iter()
            .map(|item| read_notification_field(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        patron_id: opt_text(r.get_patron_id()?)?,
        link_path: opt_text(r.get_link_path()?)?,
        group_key: opt_text(r.get_group_key()?)?,
        alert_action: r.get_alert_action()?.into(),
        alert_key: opt_text(r.get_alert_key()?)?,
    })
}

/// Encode a [`NotifyRaised`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_notify_raised(
    mut b: plugin_capnp::notify_raised::Builder<'_>,
    v: &NotifyRaised,
) -> capnp::Result<()> {
    b.set_notification_id(&v.notification_id);
    Ok(())
}

/// Decode a [`NotifyRaised`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_notify_raised(
    r: plugin_capnp::notify_raised::Reader<'_>,
) -> capnp::Result<NotifyRaised> {
    Ok(NotifyRaised {
        notification_id: r.get_notification_id()?.to_string()?,
    })
}

/// Encode a `NotifyRaiseReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_notify_raise_reply(
    b: plugin_capnp::notify_raise_reply::Builder<'_>,
    v: &Result<NotifyRaised, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_notify_raised(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `NotifyRaiseReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_notify_raise_reply(
    r: plugin_capnp::notify_raise_reply::Reader<'_>,
) -> capnp::Result<Result<NotifyRaised, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::notify_raise_reply::Ok(ok) => Ok(Ok(read_notify_raised(ok?)?)),
        plugin_capnp::notify_raise_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`AiModel`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_model(
    mut b: plugin_capnp::ai_model::Builder<'_>,
    v: &AiModel,
) -> capnp::Result<()> {
    b.set_model_id(&v.model_id);
    b.set_task(v.task.into());
    b.set_revision(&v.revision);
    if let Some(value) = v.dimensions {
        b.set_dimensions(value);
    }
    if let Some(value) = v.max_tokens {
        b.set_max_tokens(value);
    }
    {
        let mut items = b.reborrow().init_languages(list_len(v.languages.len())?);
        for (i, item) in v.languages.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`AiModel`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_model(r: plugin_capnp::ai_model::Reader<'_>) -> capnp::Result<AiModel> {
    Ok(AiModel {
        model_id: r.get_model_id()?.to_string()?,
        task: r.get_task()?.into(),
        revision: r.get_revision()?.to_string()?,
        dimensions: opt_num(r.get_dimensions()),
        max_tokens: opt_num(r.get_max_tokens()),
        languages: read_text_list(r.get_languages()?)?,
    })
}

/// Encode a [`AiModelList`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_model_list(
    mut b: plugin_capnp::ai_model_list::Builder<'_>,
    v: &AiModelList,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_models(list_len(v.models.len())?);
        for (i, item) in v.models.iter().enumerate() {
            write_ai_model(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`AiModelList`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_model_list(
    r: plugin_capnp::ai_model_list::Reader<'_>,
) -> capnp::Result<AiModelList> {
    Ok(AiModelList {
        models: r
            .get_models()?
            .iter()
            .map(|item| read_ai_model(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `AiModelsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_ai_models_reply(
    b: plugin_capnp::ai_models_reply::Builder<'_>,
    v: &Result<AiModelList, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_ai_model_list(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `AiModelsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_ai_models_reply(
    r: plugin_capnp::ai_models_reply::Reader<'_>,
) -> capnp::Result<Result<AiModelList, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::ai_models_reply::Ok(ok) => Ok(Ok(read_ai_model_list(ok?)?)),
        plugin_capnp::ai_models_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`AiEmbedText`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_embed_text(
    mut b: plugin_capnp::ai_embed_text::Builder<'_>,
    v: &AiEmbedText,
) -> capnp::Result<()> {
    b.set_text(&v.text);
    b.set_role(v.role.into());
    Ok(())
}

/// Decode a [`AiEmbedText`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_embed_text(
    r: plugin_capnp::ai_embed_text::Reader<'_>,
) -> capnp::Result<AiEmbedText> {
    Ok(AiEmbedText {
        text: r.get_text()?.to_string()?,
        role: r.get_role()?.into(),
    })
}

/// Encode a [`AiTextEmbeddingsInput`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_text_embeddings_input(
    mut b: plugin_capnp::ai_text_embeddings_input::Builder<'_>,
    v: &AiTextEmbeddingsInput,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_texts(list_len(v.texts.len())?);
        for (i, item) in v.texts.iter().enumerate() {
            write_ai_embed_text(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`AiTextEmbeddingsInput`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_text_embeddings_input(
    r: plugin_capnp::ai_text_embeddings_input::Reader<'_>,
) -> capnp::Result<AiTextEmbeddingsInput> {
    Ok(AiTextEmbeddingsInput {
        texts: r
            .get_texts()?
            .iter()
            .map(|item| read_ai_embed_text(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a [`AiTextEmbeddingsOutput`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_text_embeddings_output(
    mut b: plugin_capnp::ai_text_embeddings_output::Builder<'_>,
    v: &AiTextEmbeddingsOutput,
) -> capnp::Result<()> {
    b.set_dimensions(v.dimensions);
    b.set_vectors(&v.vectors);
    b.set_revision(&v.revision);
    {
        let mut items = b.reborrow().init_fallbacks(list_len(v.fallbacks.len())?);
        for (i, item) in v.fallbacks.iter().enumerate() {
            items.set(list_len(i)?, *item);
        }
    }
    Ok(())
}

/// Decode a [`AiTextEmbeddingsOutput`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_text_embeddings_output(
    r: plugin_capnp::ai_text_embeddings_output::Reader<'_>,
) -> capnp::Result<AiTextEmbeddingsOutput> {
    Ok(AiTextEmbeddingsOutput {
        dimensions: r.get_dimensions(),
        vectors: r.get_vectors()?.to_vec(),
        revision: r.get_revision()?.to_string()?,
        fallbacks: r.get_fallbacks()?.iter().collect::<Vec<_>>(),
    })
}

/// Encode a [`AiInput`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_input(
    mut b: plugin_capnp::ai_input::Builder<'_>,
    v: &AiInput,
) -> capnp::Result<()> {
    write_ai_text_embeddings_input(b.reborrow().init_text_embeddings(), &v.text_embeddings)?;
    Ok(())
}

/// Decode a [`AiInput`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_input(r: plugin_capnp::ai_input::Reader<'_>) -> capnp::Result<AiInput> {
    Ok(AiInput {
        text_embeddings: read_ai_text_embeddings_input(r.get_text_embeddings()?)?,
    })
}

/// Encode a [`AiOutput`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_output(
    mut b: plugin_capnp::ai_output::Builder<'_>,
    v: &AiOutput,
) -> capnp::Result<()> {
    write_ai_text_embeddings_output(b.reborrow().init_text_embeddings(), &v.text_embeddings)?;
    Ok(())
}

/// Decode a [`AiOutput`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_output(r: plugin_capnp::ai_output::Reader<'_>) -> capnp::Result<AiOutput> {
    Ok(AiOutput {
        text_embeddings: read_ai_text_embeddings_output(r.get_text_embeddings()?)?,
    })
}

/// Encode a [`AiRunParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_run_params(
    mut b: plugin_capnp::ai_run_params::Builder<'_>,
    v: &AiRunParams,
) -> capnp::Result<()> {
    b.set_model(&v.model);
    write_ai_input(b.reborrow().init_input(), &v.input)?;
    Ok(())
}

/// Decode a [`AiRunParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_run_params(
    r: plugin_capnp::ai_run_params::Reader<'_>,
) -> capnp::Result<AiRunParams> {
    Ok(AiRunParams {
        model: r.get_model()?.to_string()?,
        input: read_ai_input(r.get_input()?)?,
    })
}

/// Encode a [`AiRunOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ai_run_ok(
    mut b: plugin_capnp::ai_run_ok::Builder<'_>,
    v: &AiRunOk,
) -> capnp::Result<()> {
    write_ai_output(b.reborrow().init_output(), &v.output)?;
    if let Some(value) = &v.model {
        b.set_model(value);
    }
    Ok(())
}

/// Decode a [`AiRunOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ai_run_ok(r: plugin_capnp::ai_run_ok::Reader<'_>) -> capnp::Result<AiRunOk> {
    Ok(AiRunOk {
        output: read_ai_output(r.get_output()?)?,
        model: opt_text(r.get_model()?)?,
    })
}

/// Encode a `AiRunReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_ai_run_reply(
    b: plugin_capnp::ai_run_reply::Builder<'_>,
    v: &Result<AiRunOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_ai_run_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `AiRunReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_ai_run_reply(
    r: plugin_capnp::ai_run_reply::Reader<'_>,
) -> capnp::Result<Result<AiRunOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::ai_run_reply::Ok(ok) => Ok(Ok(read_ai_run_ok(ok?)?)),
        plugin_capnp::ai_run_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a `SocketFrame` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_socket_frame(
    mut b: plugin_capnp::socket_frame::Builder<'_>,
    v: &SocketFrame,
) -> capnp::Result<()> {
    match v {
        SocketFrame::Text(value) => {
            b.set_text(value);
        }
        SocketFrame::Binary(value) => {
            b.set_binary(value);
        }
    }
    Ok(())
}

/// Decode a `SocketFrame` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_socket_frame(r: plugin_capnp::socket_frame::Reader<'_>) -> capnp::Result<SocketFrame> {
    Ok(match r.which()? {
        plugin_capnp::socket_frame::Text(value) => SocketFrame::Text(value?.to_string()?),
        plugin_capnp::socket_frame::Binary(value) => SocketFrame::Binary(value?.to_vec()),
    })
}

/// Encode a [`SocketHeader`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_header(
    mut b: plugin_capnp::socket_header::Builder<'_>,
    v: &SocketHeader,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_value(&v.value);
    Ok(())
}

/// Decode a [`SocketHeader`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_header(
    r: plugin_capnp::socket_header::Reader<'_>,
) -> capnp::Result<SocketHeader> {
    Ok(SocketHeader {
        name: r.get_name()?.to_string()?,
        value: r.get_value()?.to_string()?,
    })
}

/// Encode a [`SocketAutoResponse`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_auto_response(
    mut b: plugin_capnp::socket_auto_response::Builder<'_>,
    v: &SocketAutoResponse,
) -> capnp::Result<()> {
    write_socket_frame(b.reborrow().init_request(), &v.request)?;
    write_socket_frame(b.reborrow().init_response(), &v.response)?;
    Ok(())
}

/// Decode a [`SocketAutoResponse`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_auto_response(
    r: plugin_capnp::socket_auto_response::Reader<'_>,
) -> capnp::Result<SocketAutoResponse> {
    Ok(SocketAutoResponse {
        request: read_socket_frame(r.get_request()?)?,
        response: read_socket_frame(r.get_response()?)?,
    })
}

/// Encode a [`SocketConnectRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_connect_request(
    mut b: plugin_capnp::socket_connect_request::Builder<'_>,
    v: &SocketConnectRequest,
) -> capnp::Result<()> {
    b.set_url(&v.url);
    {
        let mut items = b.reborrow().init_protocols(list_len(v.protocols.len())?);
        for (i, item) in v.protocols.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_headers(list_len(v.headers.len())?);
        for (i, item) in v.headers.iter().enumerate() {
            write_socket_header(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b
            .reborrow()
            .init_auto_responses(list_len(v.auto_responses.len())?);
        for (i, item) in v.auto_responses.iter().enumerate() {
            write_socket_auto_response(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_attachment(&v.attachment);
    {
        let mut items = b
            .reborrow()
            .init_trust_anchors(list_len(v.trust_anchors.len())?);
        for (i, item) in v.trust_anchors.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    b.set_server_name(&v.server_name);
    Ok(())
}

/// Decode a [`SocketConnectRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_connect_request(
    r: plugin_capnp::socket_connect_request::Reader<'_>,
) -> capnp::Result<SocketConnectRequest> {
    Ok(SocketConnectRequest {
        url: r.get_url()?.to_string()?,
        protocols: read_text_list(r.get_protocols()?)?,
        headers: r
            .get_headers()?
            .iter()
            .map(|item| read_socket_header(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        auto_responses: r
            .get_auto_responses()?
            .iter()
            .map(|item| read_socket_auto_response(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        attachment: r.get_attachment()?.to_vec(),
        trust_anchors: r
            .get_trust_anchors()?
            .iter()
            .map(|d| d.map(<[u8]>::to_vec))
            .collect::<capnp::Result<Vec<_>>>()?,
        server_name: r.get_server_name()?.to_string()?,
    })
}

/// Encode a [`SocketInfo`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_info(
    mut b: plugin_capnp::socket_info::Builder<'_>,
    v: &SocketInfo,
) -> capnp::Result<()> {
    b.set_socket(&v.socket);
    b.set_url(&v.url);
    if let Some(value) = &v.protocol {
        b.set_protocol(value);
    }
    b.set_attachment(&v.attachment);
    Ok(())
}

/// Decode a [`SocketInfo`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_info(r: plugin_capnp::socket_info::Reader<'_>) -> capnp::Result<SocketInfo> {
    Ok(SocketInfo {
        socket: r.get_socket()?.to_string()?,
        url: r.get_url()?.to_string()?,
        protocol: opt_text(r.get_protocol()?)?,
        attachment: r.get_attachment()?.to_vec(),
    })
}

/// Encode a `SocketConnectReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_socket_connect_reply(
    b: plugin_capnp::socket_connect_reply::Builder<'_>,
    v: &Result<SocketInfo, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_socket_info(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `SocketConnectReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_socket_connect_reply(
    r: plugin_capnp::socket_connect_reply::Reader<'_>,
) -> capnp::Result<Result<SocketInfo, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::socket_connect_reply::Ok(ok) => Ok(Ok(read_socket_info(ok?)?)),
        plugin_capnp::socket_connect_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`SocketList`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_list(
    mut b: plugin_capnp::socket_list::Builder<'_>,
    v: &SocketList,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_sockets(list_len(v.sockets.len())?);
        for (i, item) in v.sockets.iter().enumerate() {
            write_socket_info(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    Ok(())
}

/// Decode a [`SocketList`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_list(r: plugin_capnp::socket_list::Reader<'_>) -> capnp::Result<SocketList> {
    Ok(SocketList {
        sockets: r
            .get_sockets()?
            .iter()
            .map(|item| read_socket_info(item))
            .collect::<capnp::Result<Vec<_>>>()?,
    })
}

/// Encode a `SocketListReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_socket_list_reply(
    b: plugin_capnp::socket_list_reply::Builder<'_>,
    v: &Result<SocketList, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_socket_list(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `SocketListReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_socket_list_reply(
    r: plugin_capnp::socket_list_reply::Reader<'_>,
) -> capnp::Result<Result<SocketList, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::socket_list_reply::Ok(ok) => Ok(Ok(read_socket_list(ok?)?)),
        plugin_capnp::socket_list_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a `SocketMessageReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_socket_message_reply(
    b: plugin_capnp::socket_message_reply::Builder<'_>,
    v: &Result<SocketMessageOk, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_socket_message_ok(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `SocketMessageReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_socket_message_reply(
    r: plugin_capnp::socket_message_reply::Reader<'_>,
) -> capnp::Result<Result<SocketMessageOk, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::socket_message_reply::Ok(ok) => Ok(Ok(read_socket_message_ok(ok?)?)),
        plugin_capnp::socket_message_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`SocketMessageOk`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_message_ok(
    mut b: plugin_capnp::socket_message_ok::Builder<'_>,
    v: &SocketMessageOk,
) -> capnp::Result<()> {
    b.set_poll_events(v.poll_events);
    Ok(())
}

/// Decode a [`SocketMessageOk`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_message_ok(
    r: plugin_capnp::socket_message_ok::Reader<'_>,
) -> capnp::Result<SocketMessageOk> {
    Ok(SocketMessageOk {
        poll_events: r.get_poll_events(),
    })
}

/// Encode a [`SocketMessage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_message(
    mut b: plugin_capnp::socket_message::Builder<'_>,
    v: &SocketMessage,
) -> capnp::Result<()> {
    b.set_socket(&v.socket);
    write_socket_frame(b.reborrow().init_frame(), &v.frame)?;
    b.set_attachment(&v.attachment);
    Ok(())
}

/// Decode a [`SocketMessage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_message(
    r: plugin_capnp::socket_message::Reader<'_>,
) -> capnp::Result<SocketMessage> {
    Ok(SocketMessage {
        socket: r.get_socket()?.to_string()?,
        frame: read_socket_frame(r.get_frame()?)?,
        attachment: r.get_attachment()?.to_vec(),
    })
}

/// Encode a [`SocketClosed`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_socket_closed(
    mut b: plugin_capnp::socket_closed::Builder<'_>,
    v: &SocketClosed,
) -> capnp::Result<()> {
    b.set_socket(&v.socket);
    b.set_code(v.code);
    if let Some(value) = &v.reason {
        b.set_reason(value);
    }
    b.set_clean(v.clean);
    b.set_attachment(&v.attachment);
    Ok(())
}

/// Decode a [`SocketClosed`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_socket_closed(
    r: plugin_capnp::socket_closed::Reader<'_>,
) -> capnp::Result<SocketClosed> {
    Ok(SocketClosed {
        socket: r.get_socket()?.to_string()?,
        code: r.get_code(),
        reason: opt_text(r.get_reason()?)?,
        clean: r.get_clean(),
        attachment: r.get_attachment()?.to_vec(),
    })
}

/// Encode a [`OriginHeader`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_origin_header(
    mut b: plugin_capnp::origin_header::Builder<'_>,
    v: &OriginHeader,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_value(&v.value);
    Ok(())
}

/// Decode a [`OriginHeader`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_origin_header(
    r: plugin_capnp::origin_header::Reader<'_>,
) -> capnp::Result<OriginHeader> {
    Ok(OriginHeader {
        name: r.get_name()?.to_string()?,
        value: r.get_value()?.to_string()?,
    })
}

/// Encode a [`OriginRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_origin_request(
    mut b: plugin_capnp::origin_request::Builder<'_>,
    v: &OriginRequest,
) -> capnp::Result<()> {
    b.set_method(&v.method);
    b.set_target(&v.target);
    {
        let mut items = b.reborrow().init_headers(list_len(v.headers.len())?);
        for (i, item) in v.headers.iter().enumerate() {
            write_origin_header(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.client_address {
        b.set_client_address(value);
    }
    Ok(())
}

/// Decode a [`OriginRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_origin_request(
    r: plugin_capnp::origin_request::Reader<'_>,
) -> capnp::Result<OriginRequest> {
    Ok(OriginRequest {
        method: r.get_method()?.to_string()?,
        target: r.get_target()?.to_string()?,
        headers: r
            .get_headers()?
            .iter()
            .map(|item| read_origin_header(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        client_address: opt_text(r.get_client_address()?)?,
    })
}

/// Encode a [`OriginRefusal`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_origin_refusal(
    mut b: plugin_capnp::origin_refusal::Builder<'_>,
    v: &OriginRefusal,
) -> capnp::Result<()> {
    b.set_status(v.status);
    {
        let mut items = b.reborrow().init_headers(list_len(v.headers.len())?);
        for (i, item) in v.headers.iter().enumerate() {
            write_origin_header(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_body(&v.body);
    Ok(())
}

/// Decode a [`OriginRefusal`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_origin_refusal(
    r: plugin_capnp::origin_refusal::Reader<'_>,
) -> capnp::Result<OriginRefusal> {
    Ok(OriginRefusal {
        status: r.get_status(),
        headers: r
            .get_headers()?
            .iter()
            .map(|item| read_origin_header(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        body: r.get_body()?.to_vec(),
    })
}

/// Encode a `OriginConnected` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_origin_connected(
    b: plugin_capnp::origin_connected::Builder<'_>,
    v: &OriginConnected,
) -> capnp::Result<()> {
    match v {
        OriginConnected::Socket(value) => {
            write_socket_info(b.init_socket(), value)?;
        }
        OriginConnected::Refused(value) => {
            write_origin_refusal(b.init_refused(), value)?;
        }
    }
    Ok(())
}

/// Decode a `OriginConnected` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_origin_connected(
    r: plugin_capnp::origin_connected::Reader<'_>,
) -> capnp::Result<OriginConnected> {
    Ok(match r.which()? {
        plugin_capnp::origin_connected::Socket(value) => {
            OriginConnected::Socket(read_socket_info(value?)?)
        }
        plugin_capnp::origin_connected::Refused(value) => {
            OriginConnected::Refused(read_origin_refusal(value?)?)
        }
    })
}

/// Encode a `OriginConnectReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_origin_connect_reply(
    b: plugin_capnp::origin_connect_reply::Builder<'_>,
    v: &Result<OriginConnected, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_origin_connected(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `OriginConnectReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_origin_connect_reply(
    r: plugin_capnp::origin_connect_reply::Reader<'_>,
) -> capnp::Result<Result<OriginConnected, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::origin_connect_reply::Ok(ok) => Ok(Ok(read_origin_connected(ok?)?)),
        plugin_capnp::origin_connect_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`IngressStarted`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ingress_started(
    mut b: plugin_capnp::ingress_started::Builder<'_>,
    v: &IngressStarted,
) -> capnp::Result<()> {
    b.set_origin(&v.origin);
    Ok(())
}

/// Decode a [`IngressStarted`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ingress_started(
    r: plugin_capnp::ingress_started::Reader<'_>,
) -> capnp::Result<IngressStarted> {
    Ok(IngressStarted {
        origin: r.get_origin()?.to_string()?,
    })
}

/// Encode a `IngressStartReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_ingress_start_reply(
    b: plugin_capnp::ingress_start_reply::Builder<'_>,
    v: &Result<IngressStarted, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_ingress_started(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `IngressStartReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_ingress_start_reply(
    r: plugin_capnp::ingress_start_reply::Reader<'_>,
) -> capnp::Result<Result<IngressStarted, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::ingress_start_reply::Ok(ok) => Ok(Ok(read_ingress_started(ok?)?)),
        plugin_capnp::ingress_start_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`WebhookUrl`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_url(
    mut b: plugin_capnp::webhook_url::Builder<'_>,
    v: &WebhookUrl,
) -> capnp::Result<()> {
    if let Some(value) = &v.url {
        b.set_url(value);
    }
    Ok(())
}

/// Decode a [`WebhookUrl`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_url(r: plugin_capnp::webhook_url::Reader<'_>) -> capnp::Result<WebhookUrl> {
    Ok(WebhookUrl {
        url: opt_text(r.get_url()?)?,
    })
}

/// Encode a `WebhookUrlReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_webhook_url_reply(
    b: plugin_capnp::webhook_url_reply::Builder<'_>,
    v: &Result<WebhookUrl, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_webhook_url(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `WebhookUrlReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_webhook_url_reply(
    r: plugin_capnp::webhook_url_reply::Reader<'_>,
) -> capnp::Result<Result<WebhookUrl, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::webhook_url_reply::Ok(ok) => Ok(Ok(read_webhook_url(ok?)?)),
        plugin_capnp::webhook_url_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`WebhookPullRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_pull_request(
    mut b: plugin_capnp::webhook_pull_request::Builder<'_>,
    v: &WebhookPullRequest,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_batch_size(v.batch_size);
    b.set_visibility_timeout_ms(v.visibility_timeout_ms);
    Ok(())
}

/// Decode a [`WebhookPullRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_pull_request(
    r: plugin_capnp::webhook_pull_request::Reader<'_>,
) -> capnp::Result<WebhookPullRequest> {
    Ok(WebhookPullRequest {
        name: r.get_name()?.to_string()?,
        batch_size: r.get_batch_size(),
        visibility_timeout_ms: r.get_visibility_timeout_ms(),
    })
}

/// Encode a [`WebhookHeader`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_header(
    mut b: plugin_capnp::webhook_header::Builder<'_>,
    v: &WebhookHeader,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_value(&v.value);
    Ok(())
}

/// Decode a [`WebhookHeader`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_header(
    r: plugin_capnp::webhook_header::Reader<'_>,
) -> capnp::Result<WebhookHeader> {
    Ok(WebhookHeader {
        name: r.get_name()?.to_string()?,
        value: r.get_value()?.to_string()?,
    })
}

/// Encode a [`WebhookDelivery`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_delivery(
    mut b: plugin_capnp::webhook_delivery::Builder<'_>,
    v: &WebhookDelivery,
) -> capnp::Result<()> {
    b.set_lease_id(&v.lease_id);
    b.set_received_at_unix_ms(v.received_at_unix_ms);
    b.set_attempt(v.attempt);
    {
        let mut items = b.reborrow().init_headers(list_len(v.headers.len())?);
        for (i, item) in v.headers.iter().enumerate() {
            write_webhook_header(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_body(&v.body);
    Ok(())
}

/// Decode a [`WebhookDelivery`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_delivery(
    r: plugin_capnp::webhook_delivery::Reader<'_>,
) -> capnp::Result<WebhookDelivery> {
    Ok(WebhookDelivery {
        lease_id: r.get_lease_id()?.to_string()?,
        received_at_unix_ms: r.get_received_at_unix_ms(),
        attempt: r.get_attempt(),
        headers: r
            .get_headers()?
            .iter()
            .map(|item| read_webhook_header(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        body: r.get_body()?.to_vec(),
    })
}

/// Encode a [`WebhookPullPage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_pull_page(
    mut b: plugin_capnp::webhook_pull_page::Builder<'_>,
    v: &WebhookPullPage,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_deliveries(list_len(v.deliveries.len())?);
        for (i, item) in v.deliveries.iter().enumerate() {
            write_webhook_delivery(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    b.set_missed(v.missed);
    Ok(())
}

/// Decode a [`WebhookPullPage`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_pull_page(
    r: plugin_capnp::webhook_pull_page::Reader<'_>,
) -> capnp::Result<WebhookPullPage> {
    Ok(WebhookPullPage {
        deliveries: r
            .get_deliveries()?
            .iter()
            .map(|item| read_webhook_delivery(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        missed: r.get_missed(),
    })
}

/// Encode a `WebhookPullReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_webhook_pull_reply(
    b: plugin_capnp::webhook_pull_reply::Builder<'_>,
    v: &Result<WebhookPullPage, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_webhook_pull_page(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `WebhookPullReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_webhook_pull_reply(
    r: plugin_capnp::webhook_pull_reply::Reader<'_>,
) -> capnp::Result<Result<WebhookPullPage, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::webhook_pull_reply::Ok(ok) => Ok(Ok(read_webhook_pull_page(ok?)?)),
        plugin_capnp::webhook_pull_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`IngressHealth`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_ingress_health(
    mut b: plugin_capnp::ingress_health::Builder<'_>,
    v: &IngressHealth,
) -> capnp::Result<()> {
    b.set_serving(v.serving);
    if let Some(value) = &v.detail {
        b.set_detail(value);
    }
    Ok(())
}

/// Decode a [`IngressHealth`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_ingress_health(
    r: plugin_capnp::ingress_health::Reader<'_>,
) -> capnp::Result<IngressHealth> {
    Ok(IngressHealth {
        serving: r.get_serving(),
        detail: opt_text(r.get_detail()?)?,
    })
}

/// Encode a `IngressHealthReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_ingress_health_reply(
    b: plugin_capnp::ingress_health_reply::Builder<'_>,
    v: &Result<IngressHealth, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_ingress_health(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `IngressHealthReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_ingress_health_reply(
    r: plugin_capnp::ingress_health_reply::Reader<'_>,
) -> capnp::Result<Result<IngressHealth, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::ingress_health_reply::Ok(ok) => Ok(Ok(read_ingress_health(ok?)?)),
        plugin_capnp::ingress_health_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`WebhookAckRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_ack_request(
    mut b: plugin_capnp::webhook_ack_request::Builder<'_>,
    v: &WebhookAckRequest,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    {
        let mut items = b.reborrow().init_acks(list_len(v.acks.len())?);
        for (i, item) in v.acks.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    {
        let mut items = b.reborrow().init_retries(list_len(v.retries.len())?);
        for (i, item) in v.retries.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`WebhookAckRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_ack_request(
    r: plugin_capnp::webhook_ack_request::Reader<'_>,
) -> capnp::Result<WebhookAckRequest> {
    Ok(WebhookAckRequest {
        name: r.get_name()?.to_string()?,
        acks: read_text_list(r.get_acks()?)?,
        retries: read_text_list(r.get_retries()?)?,
    })
}

/// Encode a [`WebhookDelivered`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_webhook_delivered(
    mut b: plugin_capnp::webhook_delivered::Builder<'_>,
    v: &WebhookDelivered,
) -> capnp::Result<()> {
    b.set_name(&v.name);
    b.set_waiting(v.waiting);
    Ok(())
}

/// Decode a [`WebhookDelivered`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_webhook_delivered(
    r: plugin_capnp::webhook_delivered::Reader<'_>,
) -> capnp::Result<WebhookDelivered> {
    Ok(WebhookDelivered {
        name: r.get_name()?.to_string()?,
        waiting: r.get_waiting(),
    })
}

/// Encode a [`ProvisionGrant`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_provision_grant(
    mut b: plugin_capnp::provision_grant::Builder<'_>,
    v: &ProvisionGrant,
) -> capnp::Result<()> {
    b.set_kind(v.kind.into());
    if let Some(value) = &v.token {
        b.set_token(value);
    }
    if let Some(value) = v.expires_at_unix_ms {
        b.set_expires_at_unix_ms(value);
    }
    Ok(())
}

/// Decode a [`ProvisionGrant`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_provision_grant(
    r: plugin_capnp::provision_grant::Reader<'_>,
) -> capnp::Result<ProvisionGrant> {
    Ok(ProvisionGrant {
        kind: r.get_kind()?.into(),
        token: opt_text(r.get_token()?)?,
        expires_at_unix_ms: opt_num(r.get_expires_at_unix_ms()),
    })
}

/// Encode a [`ProvisionRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_provision_request(
    mut b: plugin_capnp::provision_request::Builder<'_>,
    v: &ProvisionRequest,
) -> capnp::Result<()> {
    write_provision_grant(b.reborrow().init_grant(), &v.grant)?;
    b.set_inputs_json(&v.inputs_json);
    Ok(())
}

/// Decode a [`ProvisionRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_provision_request(
    r: plugin_capnp::provision_request::Reader<'_>,
) -> capnp::Result<ProvisionRequest> {
    Ok(ProvisionRequest {
        grant: read_provision_grant(r.get_grant()?)?,
        inputs_json: r.get_inputs_json()?.to_string()?,
    })
}

/// Encode a [`ProvisionedSecret`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_provisioned_secret(
    mut b: plugin_capnp::provisioned_secret::Builder<'_>,
    v: &ProvisionedSecret,
) -> capnp::Result<()> {
    b.set_key(&v.key);
    b.set_value(&v.value);
    Ok(())
}

/// Decode a [`ProvisionedSecret`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_provisioned_secret(
    r: plugin_capnp::provisioned_secret::Reader<'_>,
) -> capnp::Result<ProvisionedSecret> {
    Ok(ProvisionedSecret {
        key: r.get_key()?.to_string()?,
        value: r.get_value()?.to_string()?,
    })
}

/// Encode a [`Provisioned`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_provisioned(
    mut b: plugin_capnp::provisioned::Builder<'_>,
    v: &Provisioned,
) -> capnp::Result<()> {
    b.set_settings_json(&v.settings_json);
    {
        let mut items = b.reborrow().init_secrets(list_len(v.secrets.len())?);
        for (i, item) in v.secrets.iter().enumerate() {
            write_provisioned_secret(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    {
        let mut items = b.reborrow().init_summary(list_len(v.summary.len())?);
        for (i, item) in v.summary.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`Provisioned`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_provisioned(r: plugin_capnp::provisioned::Reader<'_>) -> capnp::Result<Provisioned> {
    Ok(Provisioned {
        settings_json: r.get_settings_json()?.to_string()?,
        secrets: r
            .get_secrets()?
            .iter()
            .map(|item| read_provisioned_secret(item))
            .collect::<capnp::Result<Vec<_>>>()?,
        summary: read_text_list(r.get_summary()?)?,
    })
}

/// Encode a `ProvisionReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_provision_reply(
    b: plugin_capnp::provision_reply::Builder<'_>,
    v: &Result<Provisioned, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_provisioned(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `ProvisionReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_provision_reply(
    r: plugin_capnp::provision_reply::Reader<'_>,
) -> capnp::Result<Result<Provisioned, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::provision_reply::Ok(ok) => Ok(Ok(read_provisioned(ok?)?)),
        plugin_capnp::provision_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`RefreshCredentialsParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_refresh_credentials_params(
    mut b: plugin_capnp::refresh_credentials_params::Builder<'_>,
    v: &RefreshCredentialsParams,
) -> capnp::Result<()> {
    b.set_account_id(&v.account_id);
    b.set_credentials(&v.credentials);
    crate::rpc::write_extensible_config(b.reborrow().init_source_config(), &v.source_config);
    b.set_refresh_within_ms(v.refresh_within_ms);
    Ok(())
}

/// Decode a [`RefreshCredentialsParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_refresh_credentials_params(
    r: plugin_capnp::refresh_credentials_params::Reader<'_>,
) -> capnp::Result<RefreshCredentialsParams> {
    Ok(RefreshCredentialsParams {
        account_id: r.get_account_id()?.to_string()?,
        credentials: r.get_credentials()?.to_vec(),
        source_config: crate::rpc::read_extensible_config(r.get_source_config()?),
        refresh_within_ms: r.get_refresh_within_ms(),
    })
}

/// Encode a [`RefreshCredentialsResult`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_refresh_credentials_result(
    mut b: plugin_capnp::refresh_credentials_result::Builder<'_>,
    v: &RefreshCredentialsResult,
) -> capnp::Result<()> {
    if let Some(value) = &v.refreshed_credentials {
        b.set_refreshed_credentials(value);
    }
    if let Some(value) = v.valid_until_unix_ms {
        b.set_valid_until_unix_ms(value);
    }
    Ok(())
}

/// Decode a [`RefreshCredentialsResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_refresh_credentials_result(
    r: plugin_capnp::refresh_credentials_result::Reader<'_>,
) -> capnp::Result<RefreshCredentialsResult> {
    Ok(RefreshCredentialsResult {
        refreshed_credentials: opt_data(r.get_refreshed_credentials()?),
        valid_until_unix_ms: opt_num(r.get_valid_until_unix_ms()),
    })
}

/// Encode a `RefreshCredentialsReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_refresh_credentials_reply(
    b: plugin_capnp::refresh_credentials_reply::Builder<'_>,
    v: &Result<RefreshCredentialsResult, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_refresh_credentials_result(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `RefreshCredentialsReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_refresh_credentials_reply(
    r: plugin_capnp::refresh_credentials_reply::Reader<'_>,
) -> capnp::Result<Result<RefreshCredentialsResult, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::refresh_credentials_reply::Ok(ok) => {
            Ok(Ok(read_refresh_credentials_result(ok?)?))
        }
        plugin_capnp::refresh_credentials_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`DeprovisionRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_deprovision_request(
    mut b: plugin_capnp::deprovision_request::Builder<'_>,
    v: &DeprovisionRequest,
) -> capnp::Result<()> {
    write_provision_grant(b.reborrow().init_grant(), &v.grant)?;
    Ok(())
}

/// Decode a [`DeprovisionRequest`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_deprovision_request(
    r: plugin_capnp::deprovision_request::Reader<'_>,
) -> capnp::Result<DeprovisionRequest> {
    Ok(DeprovisionRequest {
        grant: read_provision_grant(r.get_grant()?)?,
    })
}

/// Encode a [`EventPollParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_event_poll_params(
    mut b: plugin_capnp::event_poll_params::Builder<'_>,
    v: &EventPollParams,
) -> capnp::Result<()> {
    b.set_ack_follows(v.ack_follows);
    Ok(())
}

/// Decode a [`EventPollParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_event_poll_params(
    r: plugin_capnp::event_poll_params::Reader<'_>,
) -> capnp::Result<EventPollParams> {
    Ok(EventPollParams {
        ack_follows: r.get_ack_follows(),
    })
}

/// Encode a [`EventAckParams`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_event_ack_params(
    mut b: plugin_capnp::event_ack_params::Builder<'_>,
    v: &EventAckParams,
) -> capnp::Result<()> {
    {
        let mut items = b
            .reborrow()
            .init_external_user_ids(list_len(v.external_user_ids.len())?);
        for (i, item) in v.external_user_ids.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    Ok(())
}

/// Decode a [`EventAckParams`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_event_ack_params(
    r: plugin_capnp::event_ack_params::Reader<'_>,
) -> capnp::Result<EventAckParams> {
    Ok(EventAckParams {
        external_user_ids: read_text_list(r.get_external_user_ids()?)?,
    })
}

/// Encode a [`ObservabilityBatch`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_observability_batch(
    mut b: plugin_capnp::observability_batch::Builder<'_>,
    v: &ObservabilityBatch,
) -> capnp::Result<()> {
    b.set_signal(v.signal.into());
    b.set_encoding(v.encoding.into());
    b.set_body(&v.body);
    b.set_record_count(v.record_count);
    b.set_attempt(v.attempt);
    if let Some(value) = v.dropped_records {
        b.set_dropped_records(value);
    }
    b.set_temporality(v.temporality.into());
    b.set_first_time_unix_nano(v.first_time_unix_nano);
    b.set_last_time_unix_nano(v.last_time_unix_nano);
    Ok(())
}

/// Decode a [`ObservabilityBatch`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_observability_batch(
    r: plugin_capnp::observability_batch::Reader<'_>,
) -> capnp::Result<ObservabilityBatch> {
    Ok(ObservabilityBatch {
        signal: r.get_signal()?.into(),
        encoding: r.get_encoding()?.into(),
        body: r.get_body()?.to_vec(),
        record_count: r.get_record_count(),
        attempt: r.get_attempt(),
        dropped_records: opt_num(r.get_dropped_records()),
        temporality: r.get_temporality()?.into(),
        first_time_unix_nano: r.get_first_time_unix_nano(),
        last_time_unix_nano: r.get_last_time_unix_nano(),
    })
}

/// Encode a [`ObservabilityPartial`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_observability_partial(
    mut b: plugin_capnp::observability_partial::Builder<'_>,
    v: &ObservabilityPartial,
) -> capnp::Result<()> {
    b.set_rejected_records(v.rejected_records);
    if let Some(value) = &v.message {
        b.set_message(value);
    }
    Ok(())
}

/// Decode a [`ObservabilityPartial`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_observability_partial(
    r: plugin_capnp::observability_partial::Reader<'_>,
) -> capnp::Result<ObservabilityPartial> {
    Ok(ObservabilityPartial {
        rejected_records: r.get_rejected_records(),
        message: opt_text(r.get_message()?)?,
    })
}

/// Encode a [`ObservabilityRetry`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_observability_retry(
    mut b: plugin_capnp::observability_retry::Builder<'_>,
    v: &ObservabilityRetry,
) -> capnp::Result<()> {
    if let Some(value) = v.retry_after_ms {
        b.set_retry_after_ms(value);
    }
    if let Some(value) = &v.message {
        b.set_message(value);
    }
    Ok(())
}

/// Decode a [`ObservabilityRetry`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_observability_retry(
    r: plugin_capnp::observability_retry::Reader<'_>,
) -> capnp::Result<ObservabilityRetry> {
    Ok(ObservabilityRetry {
        retry_after_ms: opt_num(r.get_retry_after_ms()),
        message: opt_text(r.get_message()?)?,
    })
}

/// Encode a `ObservabilityOutcome` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_observability_outcome(
    mut b: plugin_capnp::observability_outcome::Builder<'_>,
    v: &ObservabilityOutcome,
) -> capnp::Result<()> {
    match v {
        ObservabilityOutcome::Ok => b.set_ok(()),
        ObservabilityOutcome::Partial(value) => {
            write_observability_partial(b.init_partial(), value)?;
        }
        ObservabilityOutcome::Retry(value) => {
            write_observability_retry(b.init_retry(), value)?;
        }
        ObservabilityOutcome::Failed(value) => {
            b.set_failed(value);
        }
    }
    Ok(())
}

/// Decode a `ObservabilityOutcome` union.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_observability_outcome(
    r: plugin_capnp::observability_outcome::Reader<'_>,
) -> capnp::Result<ObservabilityOutcome> {
    Ok(match r.which()? {
        plugin_capnp::observability_outcome::Ok(()) => ObservabilityOutcome::Ok,
        plugin_capnp::observability_outcome::Partial(value) => {
            ObservabilityOutcome::Partial(read_observability_partial(value?)?)
        }
        plugin_capnp::observability_outcome::Retry(value) => {
            ObservabilityOutcome::Retry(read_observability_retry(value?)?)
        }
        plugin_capnp::observability_outcome::Failed(value) => {
            ObservabilityOutcome::Failed(value?.to_string()?)
        }
    })
}

/// Encode a `ObservabilityReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_observability_reply(
    b: plugin_capnp::observability_reply::Builder<'_>,
    v: &Result<ObservabilityOutcome, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_observability_outcome(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `ObservabilityReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_observability_reply(
    r: plugin_capnp::observability_reply::Reader<'_>,
) -> capnp::Result<Result<ObservabilityOutcome, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::observability_reply::Ok(ok) => Ok(Ok(read_observability_outcome(ok?)?)),
        plugin_capnp::observability_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Encode a [`ObservabilityQuery`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_observability_query(
    mut b: plugin_capnp::observability_query::Builder<'_>,
    v: &ObservabilityQuery,
) -> capnp::Result<()> {
    b.set_sql(&v.sql);
    b.set_start_time_unix_nano(v.start_time_unix_nano);
    b.set_end_time_unix_nano(v.end_time_unix_nano);
    b.set_max_rows(v.max_rows);
    Ok(())
}

/// Decode a [`ObservabilityQuery`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_observability_query(
    r: plugin_capnp::observability_query::Reader<'_>,
) -> capnp::Result<ObservabilityQuery> {
    Ok(ObservabilityQuery {
        sql: r.get_sql()?.to_string()?,
        start_time_unix_nano: r.get_start_time_unix_nano(),
        end_time_unix_nano: r.get_end_time_unix_nano(),
        max_rows: r.get_max_rows(),
    })
}

/// Encode a [`ObservabilityRows`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a nested field cannot be encoded.
pub fn write_observability_rows(
    mut b: plugin_capnp::observability_rows::Builder<'_>,
    v: &ObservabilityRows,
) -> capnp::Result<()> {
    {
        let mut items = b.reborrow().init_columns(list_len(v.columns.len())?);
        for (i, item) in v.columns.iter().enumerate() {
            items.set(list_len(i)?, item);
        }
    }
    b.set_rows(&v.rows);
    b.set_truncated(v.truncated);
    Ok(())
}

/// Decode a [`ObservabilityRows`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a text field is not UTF-8 or a pointer is malformed.
pub fn read_observability_rows(
    r: plugin_capnp::observability_rows::Reader<'_>,
) -> capnp::Result<ObservabilityRows> {
    Ok(ObservabilityRows {
        columns: read_text_list(r.get_columns()?)?,
        rows: r.get_rows()?.to_vec(),
        truncated: r.get_truncated(),
    })
}

/// Encode a `ObservabilityQueryReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_observability_query_reply(
    b: plugin_capnp::observability_query_reply::Builder<'_>,
    v: &Result<ObservabilityRows, crate::PluginError>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_observability_rows(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decode a `ObservabilityQueryReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_observability_query_reply(
    r: plugin_capnp::observability_query_reply::Reader<'_>,
) -> capnp::Result<Result<ObservabilityRows, crate::PluginError>> {
    match r.which()? {
        plugin_capnp::observability_query_reply::Ok(ok) => Ok(Ok(read_observability_rows(ok?)?)),
        plugin_capnp::observability_query_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

/// Number of root structs [`read_any_message`] can decode; selectors are
/// `0..READ_ANY_COUNT` in schema order.
pub const READ_ANY_COUNT: u8 = 214;

/// Decodes `bytes` as an unpacked single-segment Cap'n Proto message whose
/// root is the struct `selector` names, through that struct's `read_*`
/// codec, and drops the result.
///
/// Harness entry point for the `abi_decode` fuzz target and its corpus
/// replay: every generated decoder runs with a traversal budget derived
/// from the input size and a fixed nesting limit, so a small buffer cannot
/// expand into a large graph.
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports, or a
/// failure for a selector at or past [`READ_ANY_COUNT`].
pub fn read_any_message(selector: u8, bytes: &[u8]) -> capnp::Result<()> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    match selector {
        0 => {
            let _ = read_event_consumer_spec(
                reader.get_root::<plugin_capnp::event_consumer_spec::Reader<'_>>()?,
            )?;
        }
        1 => {
            let _ = read_plugin_capabilities(
                reader.get_root::<plugin_capnp::plugin_capabilities::Reader<'_>>()?,
            )?;
        }
        2 => {
            let _ = read_catalog_capabilities(
                reader.get_root::<plugin_capnp::catalog_capabilities::Reader<'_>>()?,
            )?;
        }
        3 => {
            let _ = read_brand(reader.get_root::<plugin_capnp::brand::Reader<'_>>()?)?;
        }
        4 => {
            let _ =
                read_config_option(reader.get_root::<plugin_capnp::config_option::Reader<'_>>()?)?;
        }
        5 => {
            let _ = read_config_option_value(
                reader.get_root::<plugin_capnp::config_option_value::Reader<'_>>()?,
            )?;
        }
        6 => {
            let _ = read_cli_schema(reader.get_root::<plugin_capnp::cli_schema::Reader<'_>>()?)?;
        }
        7 => {
            let _ = read_cli_command_spec(
                reader.get_root::<plugin_capnp::cli_command_spec::Reader<'_>>()?,
            )?;
        }
        8 => {
            let _ =
                read_cli_arg_spec(reader.get_root::<plugin_capnp::cli_arg_spec::Reader<'_>>()?)?;
        }
        9 => {
            let _ = read_cli_arg(reader.get_root::<plugin_capnp::cli_arg::Reader<'_>>()?)?;
        }
        10 => {
            let _ = read_cli_invoke_params(
                reader.get_root::<plugin_capnp::cli_invoke_params::Reader<'_>>()?,
            )?;
        }
        11 => {
            let _ = read_cli_invoke_result(
                reader.get_root::<plugin_capnp::cli_invoke_result::Reader<'_>>()?,
            )?;
        }
        12 => {
            let _ = read_cli_schema_reply(
                reader.get_root::<plugin_capnp::cli_schema_reply::Reader<'_>>()?,
            )?;
        }
        13 => {
            let _ = read_cli_invoke_reply(
                reader.get_root::<plugin_capnp::cli_invoke_reply::Reader<'_>>()?,
            )?;
        }
        14 => {
            let _ = read_database_adapter_config(
                reader.get_root::<plugin_capnp::database_adapter_config::Reader<'_>>()?,
            )?;
        }
        15 => {
            let _ = read_diagnose_result(
                reader.get_root::<plugin_capnp::diagnose_result::Reader<'_>>()?,
            )?;
        }
        16 => {
            let _ = read_diagnose_reply(
                reader.get_root::<plugin_capnp::diagnose_reply::Reader<'_>>()?,
            )?;
        }
        17 => {
            let _ = read_source_account(
                reader.get_root::<plugin_capnp::source_account::Reader<'_>>()?,
            )?;
        }
        18 => {
            let _ =
                read_login_params(reader.get_root::<plugin_capnp::login_params::Reader<'_>>()?)?;
        }
        19 => {
            let _ =
                read_sign_in_offer(reader.get_root::<plugin_capnp::sign_in_offer::Reader<'_>>()?)?;
        }
        20 => {
            let _ = read_sign_in_request(
                reader.get_root::<plugin_capnp::sign_in_request::Reader<'_>>()?,
            )?;
        }
        21 => {
            let _ = read_sign_in_response(
                reader.get_root::<plugin_capnp::sign_in_response::Reader<'_>>()?,
            )?;
        }
        22 => {
            let _ = read_sign_in_response_reply(
                reader.get_root::<plugin_capnp::sign_in_response_reply::Reader<'_>>()?,
            )?;
        }
        23 => {
            let _ =
                read_login_result(reader.get_root::<plugin_capnp::login_result::Reader<'_>>()?)?;
        }
        24 => {
            let _ = read_login_start_result(
                reader.get_root::<plugin_capnp::login_start_result::Reader<'_>>()?,
            )?;
        }
        25 => {
            let _ = read_login_complete_params(
                reader.get_root::<plugin_capnp::login_complete_params::Reader<'_>>()?,
            )?;
        }
        26 => {
            let _ = read_login_reply(reader.get_root::<plugin_capnp::login_reply::Reader<'_>>()?)?;
        }
        27 => {
            let _ = read_login_start_reply(
                reader.get_root::<plugin_capnp::login_start_reply::Reader<'_>>()?,
            )?;
        }
        28 => {
            let _ = read_account_credential(
                reader.get_root::<plugin_capnp::account_credential::Reader<'_>>()?,
            )?;
        }
        29 => {
            let _ = read_scan_params(reader.get_root::<plugin_capnp::scan_params::Reader<'_>>()?)?;
        }
        30 => {
            let _ =
                read_media_support(reader.get_root::<plugin_capnp::media_support::Reader<'_>>()?)?;
        }
        31 => {
            let _ = read_identifier(reader.get_root::<plugin_capnp::identifier::Reader<'_>>()?)?;
        }
        32 => {
            let _ = read_credit(reader.get_root::<plugin_capnp::credit::Reader<'_>>()?)?;
        }
        33 => {
            let _ = read_genre_label_piece(
                reader.get_root::<plugin_capnp::genre_label_piece::Reader<'_>>()?,
            )?;
        }
        34 => {
            let _ = read_genre_label(reader.get_root::<plugin_capnp::genre_label::Reader<'_>>()?)?;
        }
        35 => {
            let _ =
                read_series_entry(reader.get_root::<plugin_capnp::series_entry::Reader<'_>>()?)?;
        }
        36 => {
            let _ = read_scan_book(reader.get_root::<plugin_capnp::scan_book::Reader<'_>>()?)?;
        }
        37 => {
            let _ = read_scan_page(reader.get_root::<plugin_capnp::scan_page::Reader<'_>>()?)?;
        }
        38 => {
            let _ = read_scan_reply(reader.get_root::<plugin_capnp::scan_reply::Reader<'_>>()?)?;
        }
        39 => {
            let _ =
                read_fetch_options(reader.get_root::<plugin_capnp::fetch_options::Reader<'_>>()?)?;
        }
        40 => {
            let _ = read_fetch_title_params(
                reader.get_root::<plugin_capnp::fetch_title_params::Reader<'_>>()?,
            )?;
        }
        41 => {
            let _ =
                read_fetch_resume(reader.get_root::<plugin_capnp::fetch_resume::Reader<'_>>()?)?;
        }
        42 => {
            let _ = read_chapter_marker(
                reader.get_root::<plugin_capnp::chapter_marker::Reader<'_>>()?,
            )?;
        }
        43 => {
            let _ = read_source_accounts(
                reader.get_root::<plugin_capnp::source_accounts::Reader<'_>>()?,
            )?;
        }
        44 => {
            let _ = read_source_accounts_reply(
                reader.get_root::<plugin_capnp::source_accounts_reply::Reader<'_>>()?,
            )?;
        }
        45 => {
            let _ = read_search_catalog_params(
                reader.get_root::<plugin_capnp::search_catalog_params::Reader<'_>>()?,
            )?;
        }
        46 => {
            let _ = read_expand_candidates_params(
                reader.get_root::<plugin_capnp::expand_candidates_params::Reader<'_>>()?,
            )?;
        }
        47 => {
            let _ = read_purchase_hint_params(
                reader.get_root::<plugin_capnp::purchase_hint_params::Reader<'_>>()?,
            )?;
        }
        48 => {
            let _ = read_list_deals_params(
                reader.get_root::<plugin_capnp::list_deals_params::Reader<'_>>()?,
            )?;
        }
        49 => {
            let _ = read_catalog_detail_params(
                reader.get_root::<plugin_capnp::catalog_detail_params::Reader<'_>>()?,
            )?;
        }
        50 => {
            let _ = read_revoke_account_params(
                reader.get_root::<plugin_capnp::revoke_account_params::Reader<'_>>()?,
            )?;
        }
        51 => {
            let _ = read_catalog_hit(reader.get_root::<plugin_capnp::catalog_hit::Reader<'_>>()?)?;
        }
        52 => {
            let _ =
                read_catalog_hits(reader.get_root::<plugin_capnp::catalog_hits::Reader<'_>>()?)?;
        }
        53 => {
            let _ = read_catalog_hits_reply(
                reader.get_root::<plugin_capnp::catalog_hits_reply::Reader<'_>>()?,
            )?;
        }
        54 => {
            let _ = read_catalog_detail(
                reader.get_root::<plugin_capnp::catalog_detail::Reader<'_>>()?,
            )?;
        }
        55 => {
            let _ = read_catalog_detail_reply(
                reader.get_root::<plugin_capnp::catalog_detail_reply::Reader<'_>>()?,
            )?;
        }
        56 => {
            let _ = read_list_series_params(
                reader.get_root::<plugin_capnp::list_series_params::Reader<'_>>()?,
            )?;
        }
        57 => {
            let _ = read_list_contributor_params(
                reader.get_root::<plugin_capnp::list_contributor_params::Reader<'_>>()?,
            )?;
        }
        58 => {
            let _ = read_entity_profile(
                reader.get_root::<plugin_capnp::entity_profile::Reader<'_>>()?,
            )?;
        }
        59 => {
            let _ = read_entity_listing(
                reader.get_root::<plugin_capnp::entity_listing::Reader<'_>>()?,
            )?;
        }
        60 => {
            let _ = read_entity_listing_reply(
                reader.get_root::<plugin_capnp::entity_listing_reply::Reader<'_>>()?,
            )?;
        }
        61 => {
            let _ = read_feed_attribution(
                reader.get_root::<plugin_capnp::feed_attribution::Reader<'_>>()?,
            )?;
        }
        62 => {
            let _ = read_feed_descriptor(
                reader.get_root::<plugin_capnp::feed_descriptor::Reader<'_>>()?,
            )?;
        }
        63 => {
            let _ = read_feed_list(reader.get_root::<plugin_capnp::feed_list::Reader<'_>>()?)?;
        }
        64 => {
            let _ = read_feed_list_reply(
                reader.get_root::<plugin_capnp::feed_list_reply::Reader<'_>>()?,
            )?;
        }
        65 => {
            let _ = read_read_feed_params(
                reader.get_root::<plugin_capnp::read_feed_params::Reader<'_>>()?,
            )?;
        }
        66 => {
            let _ = read_feed_entry(reader.get_root::<plugin_capnp::feed_entry::Reader<'_>>()?)?;
        }
        67 => {
            let _ = read_feed_page(reader.get_root::<plugin_capnp::feed_page::Reader<'_>>()?)?;
        }
        68 => {
            let _ = read_feed_page_reply(
                reader.get_root::<plugin_capnp::feed_page_reply::Reader<'_>>()?,
            )?;
        }
        69 => {
            let _ =
                read_purchase_hint(reader.get_root::<plugin_capnp::purchase_hint::Reader<'_>>()?)?;
        }
        70 => {
            let _ = read_purchase_hint_result(
                reader.get_root::<plugin_capnp::purchase_hint_result::Reader<'_>>()?,
            )?;
        }
        71 => {
            let _ =
                read_priced_record(reader.get_root::<plugin_capnp::priced_record::Reader<'_>>()?)?;
        }
        72 => {
            let _ = read_purchase_hint_reply(
                reader.get_root::<plugin_capnp::purchase_hint_reply::Reader<'_>>()?,
            )?;
        }
        73 => {
            let _ = read_purchase_hints_params(
                reader.get_root::<plugin_capnp::purchase_hints_params::Reader<'_>>()?,
            )?;
        }
        74 => {
            let _ = read_purchase_hints_result(
                reader.get_root::<plugin_capnp::purchase_hints_result::Reader<'_>>()?,
            )?;
        }
        75 => {
            let _ = read_purchase_hints_reply(
                reader.get_root::<plugin_capnp::purchase_hints_reply::Reader<'_>>()?,
            )?;
        }
        76 => {
            let _ =
                read_quality_offer(reader.get_root::<plugin_capnp::quality_offer::Reader<'_>>()?)?;
        }
        77 => {
            let _ = read_quality_offers_params(
                reader.get_root::<plugin_capnp::quality_offers_params::Reader<'_>>()?,
            )?;
        }
        78 => {
            let _ = read_title_quality_offer(
                reader.get_root::<plugin_capnp::title_quality_offer::Reader<'_>>()?,
            )?;
        }
        79 => {
            let _ = read_quality_offers_result(
                reader.get_root::<plugin_capnp::quality_offers_result::Reader<'_>>()?,
            )?;
        }
        80 => {
            let _ = read_quality_offers_reply(
                reader.get_root::<plugin_capnp::quality_offers_reply::Reader<'_>>()?,
            )?;
        }
        81 => {
            let _ = read_scan_library_params(
                reader.get_root::<plugin_capnp::scan_library_params::Reader<'_>>()?,
            )?;
        }
        82 => {
            let _ = read_authenticate_user_params(
                reader.get_root::<plugin_capnp::authenticate_user_params::Reader<'_>>()?,
            )?;
        }
        83 => {
            let _ =
                read_external_user(reader.get_root::<plugin_capnp::external_user::Reader<'_>>()?)?;
        }
        84 => {
            let _ = read_external_user_reply(
                reader.get_root::<plugin_capnp::external_user_reply::Reader<'_>>()?,
            )?;
        }
        85 => {
            let _ = read_event_poll_result(
                reader.get_root::<plugin_capnp::event_poll_result::Reader<'_>>()?,
            )?;
        }
        86 => {
            let _ = read_event_poll_reply(
                reader.get_root::<plugin_capnp::event_poll_reply::Reader<'_>>()?,
            )?;
        }
        87 => {
            let _ = read_listening_progress(
                reader.get_root::<plugin_capnp::listening_progress::Reader<'_>>()?,
            )?;
        }
        88 => {
            let _ = read_sync_listening_result(
                reader.get_root::<plugin_capnp::sync_listening_result::Reader<'_>>()?,
            )?;
        }
        89 => {
            let _ = read_sync_listening_reply(
                reader.get_root::<plugin_capnp::sync_listening_reply::Reader<'_>>()?,
            )?;
        }
        90 => {
            let _ =
                read_plugin_event(reader.get_root::<plugin_capnp::plugin_event::Reader<'_>>()?)?;
        }
        91 => {
            let _ = read_publish_ok(reader.get_root::<plugin_capnp::publish_ok::Reader<'_>>()?)?;
        }
        92 => {
            let _ =
                read_publish_reply(reader.get_root::<plugin_capnp::publish_reply::Reader<'_>>()?)?;
        }
        93 => {
            let _ = read_invocation(reader.get_root::<plugin_capnp::invocation::Reader<'_>>()?)?;
        }
        94 => {
            let _ =
                read_queue_message(reader.get_root::<plugin_capnp::queue_message::Reader<'_>>()?)?;
        }
        95 => {
            let _ = read_queue_batch(reader.get_root::<plugin_capnp::queue_batch::Reader<'_>>()?)?;
        }
        96 => {
            let _ = read_queue_retry(reader.get_root::<plugin_capnp::queue_retry::Reader<'_>>()?)?;
        }
        97 => {
            let _ =
                read_queue_result(reader.get_root::<plugin_capnp::queue_result::Reader<'_>>()?)?;
        }
        98 => {
            let _ = read_queue_batch_ok(
                reader.get_root::<plugin_capnp::queue_batch_ok::Reader<'_>>()?,
            )?;
        }
        99 => {
            let _ = read_queue_batch_reply(
                reader.get_root::<plugin_capnp::queue_batch_reply::Reader<'_>>()?,
            )?;
        }
        100 => {
            let _ = read_queue_send_message(
                reader.get_root::<plugin_capnp::queue_send_message::Reader<'_>>()?,
            )?;
        }
        101 => {
            let _ =
                read_queue_send_ok(reader.get_root::<plugin_capnp::queue_send_ok::Reader<'_>>()?)?;
        }
        102 => {
            let _ = read_queue_send_reply(
                reader.get_root::<plugin_capnp::queue_send_reply::Reader<'_>>()?,
            )?;
        }
        103 => {
            let _ = read_kv_put_options(
                reader.get_root::<plugin_capnp::kv_put_options::Reader<'_>>()?,
            )?;
        }
        104 => {
            let _ = read_kv_get_ok(reader.get_root::<plugin_capnp::kv_get_ok::Reader<'_>>()?)?;
        }
        105 => {
            let _ =
                read_kv_get_reply(reader.get_root::<plugin_capnp::kv_get_reply::Reader<'_>>()?)?;
        }
        106 => {
            let _ = read_kv_put_ok(reader.get_root::<plugin_capnp::kv_put_ok::Reader<'_>>()?)?;
        }
        107 => {
            let _ =
                read_kv_delete_ok(reader.get_root::<plugin_capnp::kv_delete_ok::Reader<'_>>()?)?;
        }
        108 => {
            let _ =
                read_kv_put_reply(reader.get_root::<plugin_capnp::kv_put_reply::Reader<'_>>()?)?;
        }
        109 => {
            let _ = read_kv_delete_reply(
                reader.get_root::<plugin_capnp::kv_delete_reply::Reader<'_>>()?,
            )?;
        }
        110 => {
            let _ = read_kv_list_options(
                reader.get_root::<plugin_capnp::kv_list_options::Reader<'_>>()?,
            )?;
        }
        111 => {
            let _ = read_kv_list_key(reader.get_root::<plugin_capnp::kv_list_key::Reader<'_>>()?)?;
        }
        112 => {
            let _ = read_kv_list_ok(reader.get_root::<plugin_capnp::kv_list_ok::Reader<'_>>()?)?;
        }
        113 => {
            let _ =
                read_kv_list_reply(reader.get_root::<plugin_capnp::kv_list_reply::Reader<'_>>()?)?;
        }
        114 => {
            let _ = read_scheduled_controller(
                reader.get_root::<plugin_capnp::scheduled_controller::Reader<'_>>()?,
            )?;
        }
        115 => {
            let _ = read_metadata_lookup_params(
                reader.get_root::<plugin_capnp::metadata_lookup_params::Reader<'_>>()?,
            )?;
        }
        116 => {
            let _ = read_metadata_search_params(
                reader.get_root::<plugin_capnp::metadata_search_params::Reader<'_>>()?,
            )?;
        }
        117 => {
            let _ = read_metadata_chapters_params(
                reader.get_root::<plugin_capnp::metadata_chapters_params::Reader<'_>>()?,
            )?;
        }
        118 => {
            let _ = read_metadata_record(
                reader.get_root::<plugin_capnp::metadata_record::Reader<'_>>()?,
            )?;
        }
        119 => {
            let _ = read_metadata_records(
                reader.get_root::<plugin_capnp::metadata_records::Reader<'_>>()?,
            )?;
        }
        120 => {
            let _ = read_metadata_records_reply(
                reader.get_root::<plugin_capnp::metadata_records_reply::Reader<'_>>()?,
            )?;
        }
        121 => {
            let _ = read_metadata_chapter(
                reader.get_root::<plugin_capnp::metadata_chapter::Reader<'_>>()?,
            )?;
        }
        122 => {
            let _ = read_metadata_chapters(
                reader.get_root::<plugin_capnp::metadata_chapters::Reader<'_>>()?,
            )?;
        }
        123 => {
            let _ = read_metadata_chapters_reply(
                reader.get_root::<plugin_capnp::metadata_chapters_reply::Reader<'_>>()?,
            )?;
        }
        124 => {
            let _ = read_media_download_params(
                reader.get_root::<plugin_capnp::media_download_params::Reader<'_>>()?,
            )?;
        }
        125 => {
            let _ = read_download_condition(
                reader.get_root::<plugin_capnp::download_condition::Reader<'_>>()?,
            )?;
        }
        126 => {
            let _ = read_download_result(
                reader.get_root::<plugin_capnp::download_result::Reader<'_>>()?,
            )?;
        }
        127 => {
            let _ = read_download_results(
                reader.get_root::<plugin_capnp::download_results::Reader<'_>>()?,
            )?;
        }
        128 => {
            let _ = read_download_results_reply(
                reader.get_root::<plugin_capnp::download_results_reply::Reader<'_>>()?,
            )?;
        }
        129 => {
            let _ = read_metadata_file_record(
                reader.get_root::<plugin_capnp::metadata_file_record::Reader<'_>>()?,
            )?;
        }
        130 => {
            let _ = read_metadata_file_parse_params(
                reader.get_root::<plugin_capnp::metadata_file_parse_params::Reader<'_>>()?,
            )?;
        }
        131 => {
            let _ = read_metadata_file_parsed(
                reader.get_root::<plugin_capnp::metadata_file_parsed::Reader<'_>>()?,
            )?;
        }
        132 => {
            let _ = read_metadata_file_parse_reply(
                reader.get_root::<plugin_capnp::metadata_file_parse_reply::Reader<'_>>()?,
            )?;
        }
        133 => {
            let _ = read_metadata_audio_file(
                reader.get_root::<plugin_capnp::metadata_audio_file::Reader<'_>>()?,
            )?;
        }
        134 => {
            let _ = read_metadata_file_render_params(
                reader.get_root::<plugin_capnp::metadata_file_render_params::Reader<'_>>()?,
            )?;
        }
        135 => {
            let _ = read_metadata_file_rendered(
                reader.get_root::<plugin_capnp::metadata_file_rendered::Reader<'_>>()?,
            )?;
        }
        136 => {
            let _ = read_metadata_file_render_reply(
                reader.get_root::<plugin_capnp::metadata_file_render_reply::Reader<'_>>()?,
            )?;
        }
        137 => {
            let _ = read_notification_field(
                reader.get_root::<plugin_capnp::notification_field::Reader<'_>>()?,
            )?;
        }
        138 => {
            let _ = read_notification_message(
                reader.get_root::<plugin_capnp::notification_message::Reader<'_>>()?,
            )?;
        }
        139 => {
            let _ = read_notify_destination(
                reader.get_root::<plugin_capnp::notify_destination::Reader<'_>>()?,
            )?;
        }
        140 => {
            let _ = read_notify_send_params(
                reader.get_root::<plugin_capnp::notify_send_params::Reader<'_>>()?,
            )?;
        }
        141 => {
            let _ = read_notify_sent(reader.get_root::<plugin_capnp::notify_sent::Reader<'_>>()?)?;
        }
        142 => {
            let _ = read_notify_send_reply(
                reader.get_root::<plugin_capnp::notify_send_reply::Reader<'_>>()?,
            )?;
        }
        143 => {
            let _ = read_notify_validate_params(
                reader.get_root::<plugin_capnp::notify_validate_params::Reader<'_>>()?,
            )?;
        }
        144 => {
            let _ = read_notify_validated(
                reader.get_root::<plugin_capnp::notify_validated::Reader<'_>>()?,
            )?;
        }
        145 => {
            let _ = read_notify_validate_reply(
                reader.get_root::<plugin_capnp::notify_validate_reply::Reader<'_>>()?,
            )?;
        }
        146 => {
            let _ = read_notify_deliverability_params(
                reader.get_root::<plugin_capnp::notify_deliverability_params::Reader<'_>>()?,
            )?;
        }
        147 => {
            let _ = read_notify_deliverability_check(
                reader.get_root::<plugin_capnp::notify_deliverability_check::Reader<'_>>()?,
            )?;
        }
        148 => {
            let _ = read_notify_deliverability_advice(
                reader.get_root::<plugin_capnp::notify_deliverability_advice::Reader<'_>>()?,
            )?;
        }
        149 => {
            let _ = read_notify_deliverability_report(
                reader.get_root::<plugin_capnp::notify_deliverability_report::Reader<'_>>()?,
            )?;
        }
        150 => {
            let _ = read_notify_deliverability_reply(
                reader.get_root::<plugin_capnp::notify_deliverability_reply::Reader<'_>>()?,
            )?;
        }
        151 => {
            let _ = read_notify_raise_params(
                reader.get_root::<plugin_capnp::notify_raise_params::Reader<'_>>()?,
            )?;
        }
        152 => {
            let _ =
                read_notify_raised(reader.get_root::<plugin_capnp::notify_raised::Reader<'_>>()?)?;
        }
        153 => {
            let _ = read_notify_raise_reply(
                reader.get_root::<plugin_capnp::notify_raise_reply::Reader<'_>>()?,
            )?;
        }
        154 => {
            let _ = read_ai_model(reader.get_root::<plugin_capnp::ai_model::Reader<'_>>()?)?;
        }
        155 => {
            let _ =
                read_ai_model_list(reader.get_root::<plugin_capnp::ai_model_list::Reader<'_>>()?)?;
        }
        156 => {
            let _ = read_ai_models_reply(
                reader.get_root::<plugin_capnp::ai_models_reply::Reader<'_>>()?,
            )?;
        }
        157 => {
            let _ =
                read_ai_embed_text(reader.get_root::<plugin_capnp::ai_embed_text::Reader<'_>>()?)?;
        }
        158 => {
            let _ = read_ai_text_embeddings_input(
                reader.get_root::<plugin_capnp::ai_text_embeddings_input::Reader<'_>>()?,
            )?;
        }
        159 => {
            let _ = read_ai_text_embeddings_output(
                reader.get_root::<plugin_capnp::ai_text_embeddings_output::Reader<'_>>()?,
            )?;
        }
        160 => {
            let _ = read_ai_input(reader.get_root::<plugin_capnp::ai_input::Reader<'_>>()?)?;
        }
        161 => {
            let _ = read_ai_output(reader.get_root::<plugin_capnp::ai_output::Reader<'_>>()?)?;
        }
        162 => {
            let _ =
                read_ai_run_params(reader.get_root::<plugin_capnp::ai_run_params::Reader<'_>>()?)?;
        }
        163 => {
            let _ = read_ai_run_ok(reader.get_root::<plugin_capnp::ai_run_ok::Reader<'_>>()?)?;
        }
        164 => {
            let _ =
                read_ai_run_reply(reader.get_root::<plugin_capnp::ai_run_reply::Reader<'_>>()?)?;
        }
        165 => {
            let _ =
                read_socket_frame(reader.get_root::<plugin_capnp::socket_frame::Reader<'_>>()?)?;
        }
        166 => {
            let _ =
                read_socket_header(reader.get_root::<plugin_capnp::socket_header::Reader<'_>>()?)?;
        }
        167 => {
            let _ = read_socket_auto_response(
                reader.get_root::<plugin_capnp::socket_auto_response::Reader<'_>>()?,
            )?;
        }
        168 => {
            let _ = read_socket_connect_request(
                reader.get_root::<plugin_capnp::socket_connect_request::Reader<'_>>()?,
            )?;
        }
        169 => {
            let _ = read_socket_info(reader.get_root::<plugin_capnp::socket_info::Reader<'_>>()?)?;
        }
        170 => {
            let _ = read_socket_connect_reply(
                reader.get_root::<plugin_capnp::socket_connect_reply::Reader<'_>>()?,
            )?;
        }
        171 => {
            let _ = read_socket_list(reader.get_root::<plugin_capnp::socket_list::Reader<'_>>()?)?;
        }
        172 => {
            let _ = read_socket_list_reply(
                reader.get_root::<plugin_capnp::socket_list_reply::Reader<'_>>()?,
            )?;
        }
        173 => {
            let _ = read_socket_message_reply(
                reader.get_root::<plugin_capnp::socket_message_reply::Reader<'_>>()?,
            )?;
        }
        174 => {
            let _ = read_socket_message_ok(
                reader.get_root::<plugin_capnp::socket_message_ok::Reader<'_>>()?,
            )?;
        }
        175 => {
            let _ = read_socket_message(
                reader.get_root::<plugin_capnp::socket_message::Reader<'_>>()?,
            )?;
        }
        176 => {
            let _ =
                read_socket_closed(reader.get_root::<plugin_capnp::socket_closed::Reader<'_>>()?)?;
        }
        177 => {
            let _ =
                read_origin_header(reader.get_root::<plugin_capnp::origin_header::Reader<'_>>()?)?;
        }
        178 => {
            let _ = read_origin_request(
                reader.get_root::<plugin_capnp::origin_request::Reader<'_>>()?,
            )?;
        }
        179 => {
            let _ = read_origin_refusal(
                reader.get_root::<plugin_capnp::origin_refusal::Reader<'_>>()?,
            )?;
        }
        180 => {
            let _ = read_origin_connected(
                reader.get_root::<plugin_capnp::origin_connected::Reader<'_>>()?,
            )?;
        }
        181 => {
            let _ = read_origin_connect_reply(
                reader.get_root::<plugin_capnp::origin_connect_reply::Reader<'_>>()?,
            )?;
        }
        182 => {
            let _ = read_ingress_started(
                reader.get_root::<plugin_capnp::ingress_started::Reader<'_>>()?,
            )?;
        }
        183 => {
            let _ = read_ingress_start_reply(
                reader.get_root::<plugin_capnp::ingress_start_reply::Reader<'_>>()?,
            )?;
        }
        184 => {
            let _ = read_webhook_url(reader.get_root::<plugin_capnp::webhook_url::Reader<'_>>()?)?;
        }
        185 => {
            let _ = read_webhook_url_reply(
                reader.get_root::<plugin_capnp::webhook_url_reply::Reader<'_>>()?,
            )?;
        }
        186 => {
            let _ = read_webhook_pull_request(
                reader.get_root::<plugin_capnp::webhook_pull_request::Reader<'_>>()?,
            )?;
        }
        187 => {
            let _ = read_webhook_header(
                reader.get_root::<plugin_capnp::webhook_header::Reader<'_>>()?,
            )?;
        }
        188 => {
            let _ = read_webhook_delivery(
                reader.get_root::<plugin_capnp::webhook_delivery::Reader<'_>>()?,
            )?;
        }
        189 => {
            let _ = read_webhook_pull_page(
                reader.get_root::<plugin_capnp::webhook_pull_page::Reader<'_>>()?,
            )?;
        }
        190 => {
            let _ = read_webhook_pull_reply(
                reader.get_root::<plugin_capnp::webhook_pull_reply::Reader<'_>>()?,
            )?;
        }
        191 => {
            let _ = read_ingress_health(
                reader.get_root::<plugin_capnp::ingress_health::Reader<'_>>()?,
            )?;
        }
        192 => {
            let _ = read_ingress_health_reply(
                reader.get_root::<plugin_capnp::ingress_health_reply::Reader<'_>>()?,
            )?;
        }
        193 => {
            let _ = read_webhook_ack_request(
                reader.get_root::<plugin_capnp::webhook_ack_request::Reader<'_>>()?,
            )?;
        }
        194 => {
            let _ = read_webhook_delivered(
                reader.get_root::<plugin_capnp::webhook_delivered::Reader<'_>>()?,
            )?;
        }
        195 => {
            let _ = read_provision_grant(
                reader.get_root::<plugin_capnp::provision_grant::Reader<'_>>()?,
            )?;
        }
        196 => {
            let _ = read_provision_request(
                reader.get_root::<plugin_capnp::provision_request::Reader<'_>>()?,
            )?;
        }
        197 => {
            let _ = read_provisioned_secret(
                reader.get_root::<plugin_capnp::provisioned_secret::Reader<'_>>()?,
            )?;
        }
        198 => {
            let _ = read_provisioned(reader.get_root::<plugin_capnp::provisioned::Reader<'_>>()?)?;
        }
        199 => {
            let _ = read_provision_reply(
                reader.get_root::<plugin_capnp::provision_reply::Reader<'_>>()?,
            )?;
        }
        200 => {
            let _ = read_refresh_credentials_params(
                reader.get_root::<plugin_capnp::refresh_credentials_params::Reader<'_>>()?,
            )?;
        }
        201 => {
            let _ = read_refresh_credentials_result(
                reader.get_root::<plugin_capnp::refresh_credentials_result::Reader<'_>>()?,
            )?;
        }
        202 => {
            let _ = read_refresh_credentials_reply(
                reader.get_root::<plugin_capnp::refresh_credentials_reply::Reader<'_>>()?,
            )?;
        }
        203 => {
            let _ = read_deprovision_request(
                reader.get_root::<plugin_capnp::deprovision_request::Reader<'_>>()?,
            )?;
        }
        204 => {
            let _ = read_event_poll_params(
                reader.get_root::<plugin_capnp::event_poll_params::Reader<'_>>()?,
            )?;
        }
        205 => {
            let _ = read_event_ack_params(
                reader.get_root::<plugin_capnp::event_ack_params::Reader<'_>>()?,
            )?;
        }
        206 => {
            let _ = read_observability_batch(
                reader.get_root::<plugin_capnp::observability_batch::Reader<'_>>()?,
            )?;
        }
        207 => {
            let _ = read_observability_partial(
                reader.get_root::<plugin_capnp::observability_partial::Reader<'_>>()?,
            )?;
        }
        208 => {
            let _ = read_observability_retry(
                reader.get_root::<plugin_capnp::observability_retry::Reader<'_>>()?,
            )?;
        }
        209 => {
            let _ = read_observability_outcome(
                reader.get_root::<plugin_capnp::observability_outcome::Reader<'_>>()?,
            )?;
        }
        210 => {
            let _ = read_observability_reply(
                reader.get_root::<plugin_capnp::observability_reply::Reader<'_>>()?,
            )?;
        }
        211 => {
            let _ = read_observability_query(
                reader.get_root::<plugin_capnp::observability_query::Reader<'_>>()?,
            )?;
        }
        212 => {
            let _ = read_observability_rows(
                reader.get_root::<plugin_capnp::observability_rows::Reader<'_>>()?,
            )?;
        }
        213 => {
            let _ = read_observability_query_reply(
                reader.get_root::<plugin_capnp::observability_query_reply::Reader<'_>>()?,
            )?;
        }
        _ => {
            return Err(capnp::Error::failed(format!(
                "unknown read_any selector {selector}"
            )))
        }
    }
    Ok(())
}

/// Why [`roundtrip_any_message`] could not show `read(write(v)) == v`.
#[derive(Debug)]
pub enum RoundTripFailure {
    /// The input bytes did not decode; expected for arbitrary input and
    /// not a codec defect.
    Rejected(capnp::Error),
    /// A value that did decode failed to re-encode, to decode again, or
    /// came back different: a defect in a generated codec pair.
    Codec(String),
}

impl From<capnp::Error> for RoundTripFailure {
    fn from(err: capnp::Error) -> Self {
        Self::Rejected(err)
    }
}

/// Decodes `bytes` as the struct `selector` names (as [`read_any_message`]
/// does), writes the value back through that struct's `write_*` codec,
/// decodes the result and requires it to equal the first value.
///
/// Harness entry point for the `abi_roundtrip` fuzz target and its corpus
/// replay. The first decode runs under the same traversal and nesting
/// budget as [`read_any_message`]; the re-decode runs on bytes this crate
/// produced from an already bounded value, so it uses the default budget.
/// Equality is the DTO's `PartialEq`; because `NaN != NaN`, two values
/// that `PartialEq` separates still count as equal when their `Debug`
/// renderings agree (a field-by-field comparison that prints every NaN
/// the same way and keeps `-0.0` apart from `0.0`) and the re-decoded
/// value re-encodes to the same bytes (which also covers fields whose
/// `Debug` redacts).
///
/// # Errors
///
/// [`RoundTripFailure::Rejected`] when the input does not decode or the
/// selector is at or past [`READ_ANY_COUNT`]; [`RoundTripFailure::Codec`]
/// when the decoded value does not survive `write_*` then `read_*` intact.
pub fn roundtrip_any_message(selector: u8, bytes: &[u8]) -> Result<(), RoundTripFailure> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    match selector {
        0 => {
            let first = read_event_consumer_spec(
                reader.get_root::<plugin_capnp::event_consumer_spec::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_event_consumer_spec(
                message.init_root::<plugin_capnp::event_consumer_spec::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_event_consumer_spec(
                    again.get_root::<plugin_capnp::event_consumer_spec::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_event_consumer_spec(
                    message.init_root::<plugin_capnp::event_consumer_spec::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EventConsumerSpec value".to_string(),
                    ));
                }
            }
        }
        1 => {
            let first = read_plugin_capabilities(
                reader.get_root::<plugin_capnp::plugin_capabilities::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_plugin_capabilities(
                message.init_root::<plugin_capnp::plugin_capabilities::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_plugin_capabilities(
                    again.get_root::<plugin_capnp::plugin_capabilities::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_plugin_capabilities(
                    message.init_root::<plugin_capnp::plugin_capabilities::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PluginCapabilities value".to_string(),
                    ));
                }
            }
        }
        2 => {
            let first = read_catalog_capabilities(
                reader.get_root::<plugin_capnp::catalog_capabilities::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_capabilities(
                message.init_root::<plugin_capnp::catalog_capabilities::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_capabilities(
                    again.get_root::<plugin_capnp::catalog_capabilities::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_capabilities(
                    message.init_root::<plugin_capnp::catalog_capabilities::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogCapabilities value".to_string(),
                    ));
                }
            }
        }
        3 => {
            let first = read_brand(reader.get_root::<plugin_capnp::brand::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_brand(
                message.init_root::<plugin_capnp::brand::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| read_brand(again.get_root::<plugin_capnp::brand::Reader<'_>>()?))
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_brand(
                    message.init_root::<plugin_capnp::brand::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded Brand value".to_string(),
                    ));
                }
            }
        }
        4 => {
            let first =
                read_config_option(reader.get_root::<plugin_capnp::config_option::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_config_option(
                message.init_root::<plugin_capnp::config_option::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_config_option(again.get_root::<plugin_capnp::config_option::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_config_option(
                    message.init_root::<plugin_capnp::config_option::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ConfigOption value".to_string(),
                    ));
                }
            }
        }
        5 => {
            let first = read_config_option_value(
                reader.get_root::<plugin_capnp::config_option_value::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_config_option_value(
                message.init_root::<plugin_capnp::config_option_value::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_config_option_value(
                    again.get_root::<plugin_capnp::config_option_value::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_config_option_value(
                    message.init_root::<plugin_capnp::config_option_value::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ConfigOptionValue value".to_string(),
                    ));
                }
            }
        }
        6 => {
            let first =
                read_cli_schema(reader.get_root::<plugin_capnp::cli_schema::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_schema(
                message.init_root::<plugin_capnp::cli_schema::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_schema(again.get_root::<plugin_capnp::cli_schema::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_schema(
                    message.init_root::<plugin_capnp::cli_schema::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliSchema value".to_string(),
                    ));
                }
            }
        }
        7 => {
            let first = read_cli_command_spec(
                reader.get_root::<plugin_capnp::cli_command_spec::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_command_spec(
                message.init_root::<plugin_capnp::cli_command_spec::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_command_spec(
                    again.get_root::<plugin_capnp::cli_command_spec::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_command_spec(
                    message.init_root::<plugin_capnp::cli_command_spec::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliCommandSpec value".to_string(),
                    ));
                }
            }
        }
        8 => {
            let first =
                read_cli_arg_spec(reader.get_root::<plugin_capnp::cli_arg_spec::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_arg_spec(
                message.init_root::<plugin_capnp::cli_arg_spec::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_arg_spec(again.get_root::<plugin_capnp::cli_arg_spec::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_arg_spec(
                    message.init_root::<plugin_capnp::cli_arg_spec::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliArgSpec value".to_string(),
                    ));
                }
            }
        }
        9 => {
            let first = read_cli_arg(reader.get_root::<plugin_capnp::cli_arg::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_arg(
                message.init_root::<plugin_capnp::cli_arg::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| read_cli_arg(again.get_root::<plugin_capnp::cli_arg::Reader<'_>>()?))
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_arg(
                    message.init_root::<plugin_capnp::cli_arg::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliArg value".to_string(),
                    ));
                }
            }
        }
        10 => {
            let first = read_cli_invoke_params(
                reader.get_root::<plugin_capnp::cli_invoke_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_invoke_params(
                message.init_root::<plugin_capnp::cli_invoke_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_invoke_params(
                    again.get_root::<plugin_capnp::cli_invoke_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_invoke_params(
                    message.init_root::<plugin_capnp::cli_invoke_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliInvokeParams value".to_string(),
                    ));
                }
            }
        }
        11 => {
            let first = read_cli_invoke_result(
                reader.get_root::<plugin_capnp::cli_invoke_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_invoke_result(
                message.init_root::<plugin_capnp::cli_invoke_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_invoke_result(
                    again.get_root::<plugin_capnp::cli_invoke_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_invoke_result(
                    message.init_root::<plugin_capnp::cli_invoke_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliInvokeResult value".to_string(),
                    ));
                }
            }
        }
        12 => {
            let first = read_cli_schema_reply(
                reader.get_root::<plugin_capnp::cli_schema_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_schema_reply(
                message.init_root::<plugin_capnp::cli_schema_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_schema_reply(
                    again.get_root::<plugin_capnp::cli_schema_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_schema_reply(
                    message.init_root::<plugin_capnp::cli_schema_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliSchemaReply value".to_string(),
                    ));
                }
            }
        }
        13 => {
            let first = read_cli_invoke_reply(
                reader.get_root::<plugin_capnp::cli_invoke_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_cli_invoke_reply(
                message.init_root::<plugin_capnp::cli_invoke_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_cli_invoke_reply(
                    again.get_root::<plugin_capnp::cli_invoke_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_cli_invoke_reply(
                    message.init_root::<plugin_capnp::cli_invoke_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CliInvokeReply value".to_string(),
                    ));
                }
            }
        }
        14 => {
            let first = read_database_adapter_config(
                reader.get_root::<plugin_capnp::database_adapter_config::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_database_adapter_config(
                message.init_root::<plugin_capnp::database_adapter_config::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_database_adapter_config(
                    again.get_root::<plugin_capnp::database_adapter_config::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_database_adapter_config(
                    message.init_root::<plugin_capnp::database_adapter_config::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DatabaseAdapterConfig value".to_string(),
                    ));
                }
            }
        }
        15 => {
            let first = read_diagnose_result(
                reader.get_root::<plugin_capnp::diagnose_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_diagnose_result(
                message.init_root::<plugin_capnp::diagnose_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_diagnose_result(again.get_root::<plugin_capnp::diagnose_result::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_diagnose_result(
                    message.init_root::<plugin_capnp::diagnose_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DiagnoseResult value".to_string(),
                    ));
                }
            }
        }
        16 => {
            let first = read_diagnose_reply(
                reader.get_root::<plugin_capnp::diagnose_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_diagnose_reply(
                message.init_root::<plugin_capnp::diagnose_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_diagnose_reply(again.get_root::<plugin_capnp::diagnose_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_diagnose_reply(
                    message.init_root::<plugin_capnp::diagnose_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DiagnoseReply value".to_string(),
                    ));
                }
            }
        }
        17 => {
            let first = read_source_account(
                reader.get_root::<plugin_capnp::source_account::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_source_account(
                message.init_root::<plugin_capnp::source_account::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_source_account(again.get_root::<plugin_capnp::source_account::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_source_account(
                    message.init_root::<plugin_capnp::source_account::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SourceAccount value".to_string(),
                    ));
                }
            }
        }
        18 => {
            let first =
                read_login_params(reader.get_root::<plugin_capnp::login_params::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_login_params(
                message.init_root::<plugin_capnp::login_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_login_params(again.get_root::<plugin_capnp::login_params::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_login_params(
                    message.init_root::<plugin_capnp::login_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded LoginParams value".to_string(),
                    ));
                }
            }
        }
        19 => {
            let first =
                read_sign_in_offer(reader.get_root::<plugin_capnp::sign_in_offer::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_sign_in_offer(
                message.init_root::<plugin_capnp::sign_in_offer::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_sign_in_offer(again.get_root::<plugin_capnp::sign_in_offer::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_sign_in_offer(
                    message.init_root::<plugin_capnp::sign_in_offer::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SignInOffer value".to_string(),
                    ));
                }
            }
        }
        20 => {
            let first = read_sign_in_request(
                reader.get_root::<plugin_capnp::sign_in_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_sign_in_request(
                message.init_root::<plugin_capnp::sign_in_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_sign_in_request(again.get_root::<plugin_capnp::sign_in_request::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_sign_in_request(
                    message.init_root::<plugin_capnp::sign_in_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SignInRequest value".to_string(),
                    ));
                }
            }
        }
        21 => {
            let first = read_sign_in_response(
                reader.get_root::<plugin_capnp::sign_in_response::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_sign_in_response(
                message.init_root::<plugin_capnp::sign_in_response::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_sign_in_response(
                    again.get_root::<plugin_capnp::sign_in_response::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_sign_in_response(
                    message.init_root::<plugin_capnp::sign_in_response::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SignInResponse value".to_string(),
                    ));
                }
            }
        }
        22 => {
            let first = read_sign_in_response_reply(
                reader.get_root::<plugin_capnp::sign_in_response_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_sign_in_response_reply(
                message.init_root::<plugin_capnp::sign_in_response_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_sign_in_response_reply(
                    again.get_root::<plugin_capnp::sign_in_response_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_sign_in_response_reply(
                    message.init_root::<plugin_capnp::sign_in_response_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SignInResponseReply value".to_string(),
                    ));
                }
            }
        }
        23 => {
            let first =
                read_login_result(reader.get_root::<plugin_capnp::login_result::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_login_result(
                message.init_root::<plugin_capnp::login_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_login_result(again.get_root::<plugin_capnp::login_result::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_login_result(
                    message.init_root::<plugin_capnp::login_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded LoginResult value".to_string(),
                    ));
                }
            }
        }
        24 => {
            let first = read_login_start_result(
                reader.get_root::<plugin_capnp::login_start_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_login_start_result(
                message.init_root::<plugin_capnp::login_start_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_login_start_result(
                    again.get_root::<plugin_capnp::login_start_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_login_start_result(
                    message.init_root::<plugin_capnp::login_start_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded LoginStartResult value".to_string(),
                    ));
                }
            }
        }
        25 => {
            let first = read_login_complete_params(
                reader.get_root::<plugin_capnp::login_complete_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_login_complete_params(
                message.init_root::<plugin_capnp::login_complete_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_login_complete_params(
                    again.get_root::<plugin_capnp::login_complete_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_login_complete_params(
                    message.init_root::<plugin_capnp::login_complete_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded LoginCompleteParams value".to_string(),
                    ));
                }
            }
        }
        26 => {
            let first =
                read_login_reply(reader.get_root::<plugin_capnp::login_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_login_reply(
                message.init_root::<plugin_capnp::login_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_login_reply(again.get_root::<plugin_capnp::login_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_login_reply(
                    message.init_root::<plugin_capnp::login_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded LoginReply value".to_string(),
                    ));
                }
            }
        }
        27 => {
            let first = read_login_start_reply(
                reader.get_root::<plugin_capnp::login_start_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_login_start_reply(
                message.init_root::<plugin_capnp::login_start_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_login_start_reply(
                    again.get_root::<plugin_capnp::login_start_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_login_start_reply(
                    message.init_root::<plugin_capnp::login_start_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded LoginStartReply value".to_string(),
                    ));
                }
            }
        }
        28 => {
            let first = read_account_credential(
                reader.get_root::<plugin_capnp::account_credential::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_account_credential(
                message.init_root::<plugin_capnp::account_credential::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_account_credential(
                    again.get_root::<plugin_capnp::account_credential::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_account_credential(
                    message.init_root::<plugin_capnp::account_credential::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AccountCredential value".to_string(),
                    ));
                }
            }
        }
        29 => {
            let first =
                read_scan_params(reader.get_root::<plugin_capnp::scan_params::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_scan_params(
                message.init_root::<plugin_capnp::scan_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_scan_params(again.get_root::<plugin_capnp::scan_params::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_scan_params(
                    message.init_root::<plugin_capnp::scan_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ScanParams value".to_string(),
                    ));
                }
            }
        }
        30 => {
            let first =
                read_media_support(reader.get_root::<plugin_capnp::media_support::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_media_support(
                message.init_root::<plugin_capnp::media_support::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_media_support(again.get_root::<plugin_capnp::media_support::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_media_support(
                    message.init_root::<plugin_capnp::media_support::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MediaSupport value".to_string(),
                    ));
                }
            }
        }
        31 => {
            let first =
                read_identifier(reader.get_root::<plugin_capnp::identifier::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_identifier(
                message.init_root::<plugin_capnp::identifier::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_identifier(again.get_root::<plugin_capnp::identifier::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_identifier(
                    message.init_root::<plugin_capnp::identifier::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded Identifier value".to_string(),
                    ));
                }
            }
        }
        32 => {
            let first = read_credit(reader.get_root::<plugin_capnp::credit::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_credit(
                message.init_root::<plugin_capnp::credit::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| read_credit(again.get_root::<plugin_capnp::credit::Reader<'_>>()?))
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_credit(
                    message.init_root::<plugin_capnp::credit::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded Credit value".to_string(),
                    ));
                }
            }
        }
        33 => {
            let first = read_genre_label_piece(
                reader.get_root::<plugin_capnp::genre_label_piece::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_genre_label_piece(
                message.init_root::<plugin_capnp::genre_label_piece::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_genre_label_piece(
                    again.get_root::<plugin_capnp::genre_label_piece::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_genre_label_piece(
                    message.init_root::<plugin_capnp::genre_label_piece::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded GenreLabelPiece value".to_string(),
                    ));
                }
            }
        }
        34 => {
            let first =
                read_genre_label(reader.get_root::<plugin_capnp::genre_label::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_genre_label(
                message.init_root::<plugin_capnp::genre_label::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_genre_label(again.get_root::<plugin_capnp::genre_label::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_genre_label(
                    message.init_root::<plugin_capnp::genre_label::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded GenreLabel value".to_string(),
                    ));
                }
            }
        }
        35 => {
            let first =
                read_series_entry(reader.get_root::<plugin_capnp::series_entry::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_series_entry(
                message.init_root::<plugin_capnp::series_entry::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_series_entry(again.get_root::<plugin_capnp::series_entry::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_series_entry(
                    message.init_root::<plugin_capnp::series_entry::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SeriesEntry value".to_string(),
                    ));
                }
            }
        }
        36 => {
            let first = read_scan_book(reader.get_root::<plugin_capnp::scan_book::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_scan_book(
                message.init_root::<plugin_capnp::scan_book::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_scan_book(again.get_root::<plugin_capnp::scan_book::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_scan_book(
                    message.init_root::<plugin_capnp::scan_book::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ScanBook value".to_string(),
                    ));
                }
            }
        }
        37 => {
            let first = read_scan_page(reader.get_root::<plugin_capnp::scan_page::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_scan_page(
                message.init_root::<plugin_capnp::scan_page::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_scan_page(again.get_root::<plugin_capnp::scan_page::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_scan_page(
                    message.init_root::<plugin_capnp::scan_page::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ScanPage value".to_string(),
                    ));
                }
            }
        }
        38 => {
            let first =
                read_scan_reply(reader.get_root::<plugin_capnp::scan_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_scan_reply(
                message.init_root::<plugin_capnp::scan_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_scan_reply(again.get_root::<plugin_capnp::scan_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_scan_reply(
                    message.init_root::<plugin_capnp::scan_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ScanReply value".to_string(),
                    ));
                }
            }
        }
        39 => {
            let first =
                read_fetch_options(reader.get_root::<plugin_capnp::fetch_options::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_fetch_options(
                message.init_root::<plugin_capnp::fetch_options::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_fetch_options(again.get_root::<plugin_capnp::fetch_options::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_fetch_options(
                    message.init_root::<plugin_capnp::fetch_options::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FetchOptions value".to_string(),
                    ));
                }
            }
        }
        40 => {
            let first = read_fetch_title_params(
                reader.get_root::<plugin_capnp::fetch_title_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_fetch_title_params(
                message.init_root::<plugin_capnp::fetch_title_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_fetch_title_params(
                    again.get_root::<plugin_capnp::fetch_title_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_fetch_title_params(
                    message.init_root::<plugin_capnp::fetch_title_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FetchTitleParams value".to_string(),
                    ));
                }
            }
        }
        41 => {
            let first =
                read_fetch_resume(reader.get_root::<plugin_capnp::fetch_resume::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_fetch_resume(
                message.init_root::<plugin_capnp::fetch_resume::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_fetch_resume(again.get_root::<plugin_capnp::fetch_resume::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_fetch_resume(
                    message.init_root::<plugin_capnp::fetch_resume::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FetchResume value".to_string(),
                    ));
                }
            }
        }
        42 => {
            let first = read_chapter_marker(
                reader.get_root::<plugin_capnp::chapter_marker::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_chapter_marker(
                message.init_root::<plugin_capnp::chapter_marker::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_chapter_marker(again.get_root::<plugin_capnp::chapter_marker::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_chapter_marker(
                    message.init_root::<plugin_capnp::chapter_marker::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ChapterMarker value".to_string(),
                    ));
                }
            }
        }
        43 => {
            let first = read_source_accounts(
                reader.get_root::<plugin_capnp::source_accounts::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_source_accounts(
                message.init_root::<plugin_capnp::source_accounts::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_source_accounts(again.get_root::<plugin_capnp::source_accounts::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_source_accounts(
                    message.init_root::<plugin_capnp::source_accounts::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SourceAccounts value".to_string(),
                    ));
                }
            }
        }
        44 => {
            let first = read_source_accounts_reply(
                reader.get_root::<plugin_capnp::source_accounts_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_source_accounts_reply(
                message.init_root::<plugin_capnp::source_accounts_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_source_accounts_reply(
                    again.get_root::<plugin_capnp::source_accounts_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_source_accounts_reply(
                    message.init_root::<plugin_capnp::source_accounts_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SourceAccountsReply value".to_string(),
                    ));
                }
            }
        }
        45 => {
            let first = read_search_catalog_params(
                reader.get_root::<plugin_capnp::search_catalog_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_search_catalog_params(
                message.init_root::<plugin_capnp::search_catalog_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_search_catalog_params(
                    again.get_root::<plugin_capnp::search_catalog_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_search_catalog_params(
                    message.init_root::<plugin_capnp::search_catalog_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SearchCatalogParams value".to_string(),
                    ));
                }
            }
        }
        46 => {
            let first = read_expand_candidates_params(
                reader.get_root::<plugin_capnp::expand_candidates_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_expand_candidates_params(
                message.init_root::<plugin_capnp::expand_candidates_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_expand_candidates_params(
                    again.get_root::<plugin_capnp::expand_candidates_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_expand_candidates_params(
                    message.init_root::<plugin_capnp::expand_candidates_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ExpandCandidatesParams value".to_string(),
                    ));
                }
            }
        }
        47 => {
            let first = read_purchase_hint_params(
                reader.get_root::<plugin_capnp::purchase_hint_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hint_params(
                message.init_root::<plugin_capnp::purchase_hint_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hint_params(
                    again.get_root::<plugin_capnp::purchase_hint_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hint_params(
                    message.init_root::<plugin_capnp::purchase_hint_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHintParams value".to_string(),
                    ));
                }
            }
        }
        48 => {
            let first = read_list_deals_params(
                reader.get_root::<plugin_capnp::list_deals_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_list_deals_params(
                message.init_root::<plugin_capnp::list_deals_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_list_deals_params(
                    again.get_root::<plugin_capnp::list_deals_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_list_deals_params(
                    message.init_root::<plugin_capnp::list_deals_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ListDealsParams value".to_string(),
                    ));
                }
            }
        }
        49 => {
            let first = read_catalog_detail_params(
                reader.get_root::<plugin_capnp::catalog_detail_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_detail_params(
                message.init_root::<plugin_capnp::catalog_detail_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_detail_params(
                    again.get_root::<plugin_capnp::catalog_detail_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_detail_params(
                    message.init_root::<plugin_capnp::catalog_detail_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogDetailParams value".to_string(),
                    ));
                }
            }
        }
        50 => {
            let first = read_revoke_account_params(
                reader.get_root::<plugin_capnp::revoke_account_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_revoke_account_params(
                message.init_root::<plugin_capnp::revoke_account_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_revoke_account_params(
                    again.get_root::<plugin_capnp::revoke_account_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_revoke_account_params(
                    message.init_root::<plugin_capnp::revoke_account_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded RevokeAccountParams value".to_string(),
                    ));
                }
            }
        }
        51 => {
            let first =
                read_catalog_hit(reader.get_root::<plugin_capnp::catalog_hit::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_hit(
                message.init_root::<plugin_capnp::catalog_hit::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_hit(again.get_root::<plugin_capnp::catalog_hit::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_hit(
                    message.init_root::<plugin_capnp::catalog_hit::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogHit value".to_string(),
                    ));
                }
            }
        }
        52 => {
            let first =
                read_catalog_hits(reader.get_root::<plugin_capnp::catalog_hits::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_hits(
                message.init_root::<plugin_capnp::catalog_hits::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_hits(again.get_root::<plugin_capnp::catalog_hits::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_hits(
                    message.init_root::<plugin_capnp::catalog_hits::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogHits value".to_string(),
                    ));
                }
            }
        }
        53 => {
            let first = read_catalog_hits_reply(
                reader.get_root::<plugin_capnp::catalog_hits_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_hits_reply(
                message.init_root::<plugin_capnp::catalog_hits_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_hits_reply(
                    again.get_root::<plugin_capnp::catalog_hits_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_hits_reply(
                    message.init_root::<plugin_capnp::catalog_hits_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogHitsReply value".to_string(),
                    ));
                }
            }
        }
        54 => {
            let first = read_catalog_detail(
                reader.get_root::<plugin_capnp::catalog_detail::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_detail(
                message.init_root::<plugin_capnp::catalog_detail::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_detail(again.get_root::<plugin_capnp::catalog_detail::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_detail(
                    message.init_root::<plugin_capnp::catalog_detail::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogDetail value".to_string(),
                    ));
                }
            }
        }
        55 => {
            let first = read_catalog_detail_reply(
                reader.get_root::<plugin_capnp::catalog_detail_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_catalog_detail_reply(
                message.init_root::<plugin_capnp::catalog_detail_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_catalog_detail_reply(
                    again.get_root::<plugin_capnp::catalog_detail_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_catalog_detail_reply(
                    message.init_root::<plugin_capnp::catalog_detail_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded CatalogDetailReply value".to_string(),
                    ));
                }
            }
        }
        56 => {
            let first = read_list_series_params(
                reader.get_root::<plugin_capnp::list_series_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_list_series_params(
                message.init_root::<plugin_capnp::list_series_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_list_series_params(
                    again.get_root::<plugin_capnp::list_series_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_list_series_params(
                    message.init_root::<plugin_capnp::list_series_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ListSeriesParams value".to_string(),
                    ));
                }
            }
        }
        57 => {
            let first = read_list_contributor_params(
                reader.get_root::<plugin_capnp::list_contributor_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_list_contributor_params(
                message.init_root::<plugin_capnp::list_contributor_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_list_contributor_params(
                    again.get_root::<plugin_capnp::list_contributor_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_list_contributor_params(
                    message.init_root::<plugin_capnp::list_contributor_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ListContributorParams value".to_string(),
                    ));
                }
            }
        }
        58 => {
            let first = read_entity_profile(
                reader.get_root::<plugin_capnp::entity_profile::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_entity_profile(
                message.init_root::<plugin_capnp::entity_profile::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_entity_profile(again.get_root::<plugin_capnp::entity_profile::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_entity_profile(
                    message.init_root::<plugin_capnp::entity_profile::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EntityProfile value".to_string(),
                    ));
                }
            }
        }
        59 => {
            let first = read_entity_listing(
                reader.get_root::<plugin_capnp::entity_listing::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_entity_listing(
                message.init_root::<plugin_capnp::entity_listing::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_entity_listing(again.get_root::<plugin_capnp::entity_listing::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_entity_listing(
                    message.init_root::<plugin_capnp::entity_listing::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EntityListing value".to_string(),
                    ));
                }
            }
        }
        60 => {
            let first = read_entity_listing_reply(
                reader.get_root::<plugin_capnp::entity_listing_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_entity_listing_reply(
                message.init_root::<plugin_capnp::entity_listing_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_entity_listing_reply(
                    again.get_root::<plugin_capnp::entity_listing_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_entity_listing_reply(
                    message.init_root::<plugin_capnp::entity_listing_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EntityListingReply value".to_string(),
                    ));
                }
            }
        }
        61 => {
            let first = read_feed_attribution(
                reader.get_root::<plugin_capnp::feed_attribution::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_attribution(
                message.init_root::<plugin_capnp::feed_attribution::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_attribution(
                    again.get_root::<plugin_capnp::feed_attribution::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_attribution(
                    message.init_root::<plugin_capnp::feed_attribution::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedAttribution value".to_string(),
                    ));
                }
            }
        }
        62 => {
            let first = read_feed_descriptor(
                reader.get_root::<plugin_capnp::feed_descriptor::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_descriptor(
                message.init_root::<plugin_capnp::feed_descriptor::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_descriptor(again.get_root::<plugin_capnp::feed_descriptor::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_descriptor(
                    message.init_root::<plugin_capnp::feed_descriptor::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedDescriptor value".to_string(),
                    ));
                }
            }
        }
        63 => {
            let first = read_feed_list(reader.get_root::<plugin_capnp::feed_list::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_list(
                message.init_root::<plugin_capnp::feed_list::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_list(again.get_root::<plugin_capnp::feed_list::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_list(
                    message.init_root::<plugin_capnp::feed_list::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedList value".to_string(),
                    ));
                }
            }
        }
        64 => {
            let first = read_feed_list_reply(
                reader.get_root::<plugin_capnp::feed_list_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_list_reply(
                message.init_root::<plugin_capnp::feed_list_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_list_reply(again.get_root::<plugin_capnp::feed_list_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_list_reply(
                    message.init_root::<plugin_capnp::feed_list_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedListReply value".to_string(),
                    ));
                }
            }
        }
        65 => {
            let first = read_read_feed_params(
                reader.get_root::<plugin_capnp::read_feed_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_read_feed_params(
                message.init_root::<plugin_capnp::read_feed_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_read_feed_params(
                    again.get_root::<plugin_capnp::read_feed_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_read_feed_params(
                    message.init_root::<plugin_capnp::read_feed_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ReadFeedParams value".to_string(),
                    ));
                }
            }
        }
        66 => {
            let first =
                read_feed_entry(reader.get_root::<plugin_capnp::feed_entry::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_entry(
                message.init_root::<plugin_capnp::feed_entry::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_entry(again.get_root::<plugin_capnp::feed_entry::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_entry(
                    message.init_root::<plugin_capnp::feed_entry::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedEntry value".to_string(),
                    ));
                }
            }
        }
        67 => {
            let first = read_feed_page(reader.get_root::<plugin_capnp::feed_page::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_page(
                message.init_root::<plugin_capnp::feed_page::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_page(again.get_root::<plugin_capnp::feed_page::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_page(
                    message.init_root::<plugin_capnp::feed_page::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedPage value".to_string(),
                    ));
                }
            }
        }
        68 => {
            let first = read_feed_page_reply(
                reader.get_root::<plugin_capnp::feed_page_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_feed_page_reply(
                message.init_root::<plugin_capnp::feed_page_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_feed_page_reply(again.get_root::<plugin_capnp::feed_page_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_feed_page_reply(
                    message.init_root::<plugin_capnp::feed_page_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded FeedPageReply value".to_string(),
                    ));
                }
            }
        }
        69 => {
            let first =
                read_purchase_hint(reader.get_root::<plugin_capnp::purchase_hint::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hint(
                message.init_root::<plugin_capnp::purchase_hint::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hint(again.get_root::<plugin_capnp::purchase_hint::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hint(
                    message.init_root::<plugin_capnp::purchase_hint::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHint value".to_string(),
                    ));
                }
            }
        }
        70 => {
            let first = read_purchase_hint_result(
                reader.get_root::<plugin_capnp::purchase_hint_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hint_result(
                message.init_root::<plugin_capnp::purchase_hint_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hint_result(
                    again.get_root::<plugin_capnp::purchase_hint_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hint_result(
                    message.init_root::<plugin_capnp::purchase_hint_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHintResult value".to_string(),
                    ));
                }
            }
        }
        71 => {
            let first =
                read_priced_record(reader.get_root::<plugin_capnp::priced_record::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_priced_record(
                message.init_root::<plugin_capnp::priced_record::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_priced_record(again.get_root::<plugin_capnp::priced_record::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_priced_record(
                    message.init_root::<plugin_capnp::priced_record::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PricedRecord value".to_string(),
                    ));
                }
            }
        }
        72 => {
            let first = read_purchase_hint_reply(
                reader.get_root::<plugin_capnp::purchase_hint_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hint_reply(
                message.init_root::<plugin_capnp::purchase_hint_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hint_reply(
                    again.get_root::<plugin_capnp::purchase_hint_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hint_reply(
                    message.init_root::<plugin_capnp::purchase_hint_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHintReply value".to_string(),
                    ));
                }
            }
        }
        73 => {
            let first = read_purchase_hints_params(
                reader.get_root::<plugin_capnp::purchase_hints_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hints_params(
                message.init_root::<plugin_capnp::purchase_hints_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hints_params(
                    again.get_root::<plugin_capnp::purchase_hints_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hints_params(
                    message.init_root::<plugin_capnp::purchase_hints_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHintsParams value".to_string(),
                    ));
                }
            }
        }
        74 => {
            let first = read_purchase_hints_result(
                reader.get_root::<plugin_capnp::purchase_hints_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hints_result(
                message.init_root::<plugin_capnp::purchase_hints_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hints_result(
                    again.get_root::<plugin_capnp::purchase_hints_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hints_result(
                    message.init_root::<plugin_capnp::purchase_hints_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHintsResult value".to_string(),
                    ));
                }
            }
        }
        75 => {
            let first = read_purchase_hints_reply(
                reader.get_root::<plugin_capnp::purchase_hints_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_purchase_hints_reply(
                message.init_root::<plugin_capnp::purchase_hints_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_purchase_hints_reply(
                    again.get_root::<plugin_capnp::purchase_hints_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_purchase_hints_reply(
                    message.init_root::<plugin_capnp::purchase_hints_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PurchaseHintsReply value".to_string(),
                    ));
                }
            }
        }
        76 => {
            let first =
                read_quality_offer(reader.get_root::<plugin_capnp::quality_offer::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_quality_offer(
                message.init_root::<plugin_capnp::quality_offer::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_quality_offer(again.get_root::<plugin_capnp::quality_offer::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_quality_offer(
                    message.init_root::<plugin_capnp::quality_offer::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QualityOffer value".to_string(),
                    ));
                }
            }
        }
        77 => {
            let first = read_quality_offers_params(
                reader.get_root::<plugin_capnp::quality_offers_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_quality_offers_params(
                message.init_root::<plugin_capnp::quality_offers_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_quality_offers_params(
                    again.get_root::<plugin_capnp::quality_offers_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_quality_offers_params(
                    message.init_root::<plugin_capnp::quality_offers_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QualityOffersParams value".to_string(),
                    ));
                }
            }
        }
        78 => {
            let first = read_title_quality_offer(
                reader.get_root::<plugin_capnp::title_quality_offer::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_title_quality_offer(
                message.init_root::<plugin_capnp::title_quality_offer::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_title_quality_offer(
                    again.get_root::<plugin_capnp::title_quality_offer::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_title_quality_offer(
                    message.init_root::<plugin_capnp::title_quality_offer::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded TitleQualityOffer value".to_string(),
                    ));
                }
            }
        }
        79 => {
            let first = read_quality_offers_result(
                reader.get_root::<plugin_capnp::quality_offers_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_quality_offers_result(
                message.init_root::<plugin_capnp::quality_offers_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_quality_offers_result(
                    again.get_root::<plugin_capnp::quality_offers_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_quality_offers_result(
                    message.init_root::<plugin_capnp::quality_offers_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QualityOffersResult value".to_string(),
                    ));
                }
            }
        }
        80 => {
            let first = read_quality_offers_reply(
                reader.get_root::<plugin_capnp::quality_offers_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_quality_offers_reply(
                message.init_root::<plugin_capnp::quality_offers_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_quality_offers_reply(
                    again.get_root::<plugin_capnp::quality_offers_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_quality_offers_reply(
                    message.init_root::<plugin_capnp::quality_offers_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QualityOffersReply value".to_string(),
                    ));
                }
            }
        }
        81 => {
            let first = read_scan_library_params(
                reader.get_root::<plugin_capnp::scan_library_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_scan_library_params(
                message.init_root::<plugin_capnp::scan_library_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_scan_library_params(
                    again.get_root::<plugin_capnp::scan_library_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_scan_library_params(
                    message.init_root::<plugin_capnp::scan_library_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ScanLibraryParams value".to_string(),
                    ));
                }
            }
        }
        82 => {
            let first = read_authenticate_user_params(
                reader.get_root::<plugin_capnp::authenticate_user_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_authenticate_user_params(
                message.init_root::<plugin_capnp::authenticate_user_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_authenticate_user_params(
                    again.get_root::<plugin_capnp::authenticate_user_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_authenticate_user_params(
                    message.init_root::<plugin_capnp::authenticate_user_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AuthenticateUserParams value".to_string(),
                    ));
                }
            }
        }
        83 => {
            let first =
                read_external_user(reader.get_root::<plugin_capnp::external_user::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_external_user(
                message.init_root::<plugin_capnp::external_user::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_external_user(again.get_root::<plugin_capnp::external_user::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_external_user(
                    message.init_root::<plugin_capnp::external_user::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ExternalUser value".to_string(),
                    ));
                }
            }
        }
        84 => {
            let first = read_external_user_reply(
                reader.get_root::<plugin_capnp::external_user_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_external_user_reply(
                message.init_root::<plugin_capnp::external_user_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_external_user_reply(
                    again.get_root::<plugin_capnp::external_user_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_external_user_reply(
                    message.init_root::<plugin_capnp::external_user_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ExternalUserReply value".to_string(),
                    ));
                }
            }
        }
        85 => {
            let first = read_event_poll_result(
                reader.get_root::<plugin_capnp::event_poll_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_event_poll_result(
                message.init_root::<plugin_capnp::event_poll_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_event_poll_result(
                    again.get_root::<plugin_capnp::event_poll_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_event_poll_result(
                    message.init_root::<plugin_capnp::event_poll_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EventPollResult value".to_string(),
                    ));
                }
            }
        }
        86 => {
            let first = read_event_poll_reply(
                reader.get_root::<plugin_capnp::event_poll_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_event_poll_reply(
                message.init_root::<plugin_capnp::event_poll_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_event_poll_reply(
                    again.get_root::<plugin_capnp::event_poll_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_event_poll_reply(
                    message.init_root::<plugin_capnp::event_poll_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EventPollReply value".to_string(),
                    ));
                }
            }
        }
        87 => {
            let first = read_listening_progress(
                reader.get_root::<plugin_capnp::listening_progress::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_listening_progress(
                message.init_root::<plugin_capnp::listening_progress::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_listening_progress(
                    again.get_root::<plugin_capnp::listening_progress::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_listening_progress(
                    message.init_root::<plugin_capnp::listening_progress::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ListeningProgress value".to_string(),
                    ));
                }
            }
        }
        88 => {
            let first = read_sync_listening_result(
                reader.get_root::<plugin_capnp::sync_listening_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_sync_listening_result(
                message.init_root::<plugin_capnp::sync_listening_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_sync_listening_result(
                    again.get_root::<plugin_capnp::sync_listening_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_sync_listening_result(
                    message.init_root::<plugin_capnp::sync_listening_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SyncListeningResult value".to_string(),
                    ));
                }
            }
        }
        89 => {
            let first = read_sync_listening_reply(
                reader.get_root::<plugin_capnp::sync_listening_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_sync_listening_reply(
                message.init_root::<plugin_capnp::sync_listening_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_sync_listening_reply(
                    again.get_root::<plugin_capnp::sync_listening_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_sync_listening_reply(
                    message.init_root::<plugin_capnp::sync_listening_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SyncListeningReply value".to_string(),
                    ));
                }
            }
        }
        90 => {
            let first =
                read_plugin_event(reader.get_root::<plugin_capnp::plugin_event::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_plugin_event(
                message.init_root::<plugin_capnp::plugin_event::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_plugin_event(again.get_root::<plugin_capnp::plugin_event::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_plugin_event(
                    message.init_root::<plugin_capnp::plugin_event::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PluginEvent value".to_string(),
                    ));
                }
            }
        }
        91 => {
            let first =
                read_publish_ok(reader.get_root::<plugin_capnp::publish_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_publish_ok(
                message.init_root::<plugin_capnp::publish_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_publish_ok(again.get_root::<plugin_capnp::publish_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_publish_ok(
                    message.init_root::<plugin_capnp::publish_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PublishOk value".to_string(),
                    ));
                }
            }
        }
        92 => {
            let first =
                read_publish_reply(reader.get_root::<plugin_capnp::publish_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_publish_reply(
                message.init_root::<plugin_capnp::publish_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_publish_reply(again.get_root::<plugin_capnp::publish_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_publish_reply(
                    message.init_root::<plugin_capnp::publish_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded PublishReply value".to_string(),
                    ));
                }
            }
        }
        93 => {
            let first =
                read_invocation(reader.get_root::<plugin_capnp::invocation::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_invocation(
                message.init_root::<plugin_capnp::invocation::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_invocation(again.get_root::<plugin_capnp::invocation::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_invocation(
                    message.init_root::<plugin_capnp::invocation::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded Invocation value".to_string(),
                    ));
                }
            }
        }
        94 => {
            let first =
                read_queue_message(reader.get_root::<plugin_capnp::queue_message::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_message(
                message.init_root::<plugin_capnp::queue_message::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_message(again.get_root::<plugin_capnp::queue_message::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_message(
                    message.init_root::<plugin_capnp::queue_message::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueMessage value".to_string(),
                    ));
                }
            }
        }
        95 => {
            let first =
                read_queue_batch(reader.get_root::<plugin_capnp::queue_batch::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_batch(
                message.init_root::<plugin_capnp::queue_batch::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_batch(again.get_root::<plugin_capnp::queue_batch::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_batch(
                    message.init_root::<plugin_capnp::queue_batch::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueBatch value".to_string(),
                    ));
                }
            }
        }
        96 => {
            let first =
                read_queue_retry(reader.get_root::<plugin_capnp::queue_retry::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_retry(
                message.init_root::<plugin_capnp::queue_retry::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_retry(again.get_root::<plugin_capnp::queue_retry::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_retry(
                    message.init_root::<plugin_capnp::queue_retry::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueRetry value".to_string(),
                    ));
                }
            }
        }
        97 => {
            let first =
                read_queue_result(reader.get_root::<plugin_capnp::queue_result::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_result(
                message.init_root::<plugin_capnp::queue_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_result(again.get_root::<plugin_capnp::queue_result::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_result(
                    message.init_root::<plugin_capnp::queue_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueResult value".to_string(),
                    ));
                }
            }
        }
        98 => {
            let first = read_queue_batch_ok(
                reader.get_root::<plugin_capnp::queue_batch_ok::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_batch_ok(
                message.init_root::<plugin_capnp::queue_batch_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_batch_ok(again.get_root::<plugin_capnp::queue_batch_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_batch_ok(
                    message.init_root::<plugin_capnp::queue_batch_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueBatchOk value".to_string(),
                    ));
                }
            }
        }
        99 => {
            let first = read_queue_batch_reply(
                reader.get_root::<plugin_capnp::queue_batch_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_batch_reply(
                message.init_root::<plugin_capnp::queue_batch_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_batch_reply(
                    again.get_root::<plugin_capnp::queue_batch_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_batch_reply(
                    message.init_root::<plugin_capnp::queue_batch_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueBatchReply value".to_string(),
                    ));
                }
            }
        }
        100 => {
            let first = read_queue_send_message(
                reader.get_root::<plugin_capnp::queue_send_message::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_send_message(
                message.init_root::<plugin_capnp::queue_send_message::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_send_message(
                    again.get_root::<plugin_capnp::queue_send_message::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_send_message(
                    message.init_root::<plugin_capnp::queue_send_message::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueSendMessage value".to_string(),
                    ));
                }
            }
        }
        101 => {
            let first =
                read_queue_send_ok(reader.get_root::<plugin_capnp::queue_send_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_send_ok(
                message.init_root::<plugin_capnp::queue_send_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_send_ok(again.get_root::<plugin_capnp::queue_send_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_send_ok(
                    message.init_root::<plugin_capnp::queue_send_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueSendOk value".to_string(),
                    ));
                }
            }
        }
        102 => {
            let first = read_queue_send_reply(
                reader.get_root::<plugin_capnp::queue_send_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_queue_send_reply(
                message.init_root::<plugin_capnp::queue_send_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_queue_send_reply(
                    again.get_root::<plugin_capnp::queue_send_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_queue_send_reply(
                    message.init_root::<plugin_capnp::queue_send_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded QueueSendReply value".to_string(),
                    ));
                }
            }
        }
        103 => {
            let first = read_kv_put_options(
                reader.get_root::<plugin_capnp::kv_put_options::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_put_options(
                message.init_root::<plugin_capnp::kv_put_options::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_put_options(again.get_root::<plugin_capnp::kv_put_options::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_put_options(
                    message.init_root::<plugin_capnp::kv_put_options::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvPutOptions value".to_string(),
                    ));
                }
            }
        }
        104 => {
            let first = read_kv_get_ok(reader.get_root::<plugin_capnp::kv_get_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_get_ok(
                message.init_root::<plugin_capnp::kv_get_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_get_ok(again.get_root::<plugin_capnp::kv_get_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_get_ok(
                    message.init_root::<plugin_capnp::kv_get_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvGetOk value".to_string(),
                    ));
                }
            }
        }
        105 => {
            let first =
                read_kv_get_reply(reader.get_root::<plugin_capnp::kv_get_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_get_reply(
                message.init_root::<plugin_capnp::kv_get_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_get_reply(again.get_root::<plugin_capnp::kv_get_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_get_reply(
                    message.init_root::<plugin_capnp::kv_get_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvGetReply value".to_string(),
                    ));
                }
            }
        }
        106 => {
            let first = read_kv_put_ok(reader.get_root::<plugin_capnp::kv_put_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_put_ok(
                message.init_root::<plugin_capnp::kv_put_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_put_ok(again.get_root::<plugin_capnp::kv_put_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_put_ok(
                    message.init_root::<plugin_capnp::kv_put_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvPutOk value".to_string(),
                    ));
                }
            }
        }
        107 => {
            let first =
                read_kv_delete_ok(reader.get_root::<plugin_capnp::kv_delete_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_delete_ok(
                message.init_root::<plugin_capnp::kv_delete_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_delete_ok(again.get_root::<plugin_capnp::kv_delete_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_delete_ok(
                    message.init_root::<plugin_capnp::kv_delete_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvDeleteOk value".to_string(),
                    ));
                }
            }
        }
        108 => {
            let first =
                read_kv_put_reply(reader.get_root::<plugin_capnp::kv_put_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_put_reply(
                message.init_root::<plugin_capnp::kv_put_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_put_reply(again.get_root::<plugin_capnp::kv_put_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_put_reply(
                    message.init_root::<plugin_capnp::kv_put_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvPutReply value".to_string(),
                    ));
                }
            }
        }
        109 => {
            let first = read_kv_delete_reply(
                reader.get_root::<plugin_capnp::kv_delete_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_delete_reply(
                message.init_root::<plugin_capnp::kv_delete_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_delete_reply(again.get_root::<plugin_capnp::kv_delete_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_delete_reply(
                    message.init_root::<plugin_capnp::kv_delete_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvDeleteReply value".to_string(),
                    ));
                }
            }
        }
        110 => {
            let first = read_kv_list_options(
                reader.get_root::<plugin_capnp::kv_list_options::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_list_options(
                message.init_root::<plugin_capnp::kv_list_options::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_list_options(again.get_root::<plugin_capnp::kv_list_options::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_list_options(
                    message.init_root::<plugin_capnp::kv_list_options::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvListOptions value".to_string(),
                    ));
                }
            }
        }
        111 => {
            let first =
                read_kv_list_key(reader.get_root::<plugin_capnp::kv_list_key::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_list_key(
                message.init_root::<plugin_capnp::kv_list_key::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_list_key(again.get_root::<plugin_capnp::kv_list_key::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_list_key(
                    message.init_root::<plugin_capnp::kv_list_key::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvListKey value".to_string(),
                    ));
                }
            }
        }
        112 => {
            let first =
                read_kv_list_ok(reader.get_root::<plugin_capnp::kv_list_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_list_ok(
                message.init_root::<plugin_capnp::kv_list_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_list_ok(again.get_root::<plugin_capnp::kv_list_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_list_ok(
                    message.init_root::<plugin_capnp::kv_list_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvListOk value".to_string(),
                    ));
                }
            }
        }
        113 => {
            let first =
                read_kv_list_reply(reader.get_root::<plugin_capnp::kv_list_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_kv_list_reply(
                message.init_root::<plugin_capnp::kv_list_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_kv_list_reply(again.get_root::<plugin_capnp::kv_list_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_kv_list_reply(
                    message.init_root::<plugin_capnp::kv_list_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded KvListReply value".to_string(),
                    ));
                }
            }
        }
        114 => {
            let first = read_scheduled_controller(
                reader.get_root::<plugin_capnp::scheduled_controller::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_scheduled_controller(
                message.init_root::<plugin_capnp::scheduled_controller::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_scheduled_controller(
                    again.get_root::<plugin_capnp::scheduled_controller::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_scheduled_controller(
                    message.init_root::<plugin_capnp::scheduled_controller::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ScheduledController value".to_string(),
                    ));
                }
            }
        }
        115 => {
            let first = read_metadata_lookup_params(
                reader.get_root::<plugin_capnp::metadata_lookup_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_lookup_params(
                message.init_root::<plugin_capnp::metadata_lookup_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_lookup_params(
                    again.get_root::<plugin_capnp::metadata_lookup_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_lookup_params(
                    message.init_root::<plugin_capnp::metadata_lookup_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataLookupParams value".to_string(),
                    ));
                }
            }
        }
        116 => {
            let first = read_metadata_search_params(
                reader.get_root::<plugin_capnp::metadata_search_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_search_params(
                message.init_root::<plugin_capnp::metadata_search_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_search_params(
                    again.get_root::<plugin_capnp::metadata_search_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_search_params(
                    message.init_root::<plugin_capnp::metadata_search_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataSearchParams value".to_string(),
                    ));
                }
            }
        }
        117 => {
            let first = read_metadata_chapters_params(
                reader.get_root::<plugin_capnp::metadata_chapters_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_chapters_params(
                message.init_root::<plugin_capnp::metadata_chapters_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_chapters_params(
                    again.get_root::<plugin_capnp::metadata_chapters_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_chapters_params(
                    message.init_root::<plugin_capnp::metadata_chapters_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataChaptersParams value".to_string(),
                    ));
                }
            }
        }
        118 => {
            let first = read_metadata_record(
                reader.get_root::<plugin_capnp::metadata_record::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_record(
                message.init_root::<plugin_capnp::metadata_record::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_record(again.get_root::<plugin_capnp::metadata_record::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_record(
                    message.init_root::<plugin_capnp::metadata_record::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataRecord value".to_string(),
                    ));
                }
            }
        }
        119 => {
            let first = read_metadata_records(
                reader.get_root::<plugin_capnp::metadata_records::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_records(
                message.init_root::<plugin_capnp::metadata_records::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_records(
                    again.get_root::<plugin_capnp::metadata_records::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_records(
                    message.init_root::<plugin_capnp::metadata_records::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataRecords value".to_string(),
                    ));
                }
            }
        }
        120 => {
            let first = read_metadata_records_reply(
                reader.get_root::<plugin_capnp::metadata_records_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_records_reply(
                message.init_root::<plugin_capnp::metadata_records_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_records_reply(
                    again.get_root::<plugin_capnp::metadata_records_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_records_reply(
                    message.init_root::<plugin_capnp::metadata_records_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataRecordsReply value".to_string(),
                    ));
                }
            }
        }
        121 => {
            let first = read_metadata_chapter(
                reader.get_root::<plugin_capnp::metadata_chapter::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_chapter(
                message.init_root::<plugin_capnp::metadata_chapter::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_chapter(
                    again.get_root::<plugin_capnp::metadata_chapter::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_chapter(
                    message.init_root::<plugin_capnp::metadata_chapter::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataChapter value".to_string(),
                    ));
                }
            }
        }
        122 => {
            let first = read_metadata_chapters(
                reader.get_root::<plugin_capnp::metadata_chapters::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_chapters(
                message.init_root::<plugin_capnp::metadata_chapters::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_chapters(
                    again.get_root::<plugin_capnp::metadata_chapters::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_chapters(
                    message.init_root::<plugin_capnp::metadata_chapters::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataChapters value".to_string(),
                    ));
                }
            }
        }
        123 => {
            let first = read_metadata_chapters_reply(
                reader.get_root::<plugin_capnp::metadata_chapters_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_chapters_reply(
                message.init_root::<plugin_capnp::metadata_chapters_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_chapters_reply(
                    again.get_root::<plugin_capnp::metadata_chapters_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_chapters_reply(
                    message.init_root::<plugin_capnp::metadata_chapters_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataChaptersReply value".to_string(),
                    ));
                }
            }
        }
        124 => {
            let first = read_media_download_params(
                reader.get_root::<plugin_capnp::media_download_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_media_download_params(
                message.init_root::<plugin_capnp::media_download_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_media_download_params(
                    again.get_root::<plugin_capnp::media_download_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_media_download_params(
                    message.init_root::<plugin_capnp::media_download_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MediaDownloadParams value".to_string(),
                    ));
                }
            }
        }
        125 => {
            let first = read_download_condition(
                reader.get_root::<plugin_capnp::download_condition::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_download_condition(
                message.init_root::<plugin_capnp::download_condition::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_download_condition(
                    again.get_root::<plugin_capnp::download_condition::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_download_condition(
                    message.init_root::<plugin_capnp::download_condition::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DownloadCondition value".to_string(),
                    ));
                }
            }
        }
        126 => {
            let first = read_download_result(
                reader.get_root::<plugin_capnp::download_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_download_result(
                message.init_root::<plugin_capnp::download_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_download_result(again.get_root::<plugin_capnp::download_result::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_download_result(
                    message.init_root::<plugin_capnp::download_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DownloadResult value".to_string(),
                    ));
                }
            }
        }
        127 => {
            let first = read_download_results(
                reader.get_root::<plugin_capnp::download_results::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_download_results(
                message.init_root::<plugin_capnp::download_results::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_download_results(
                    again.get_root::<plugin_capnp::download_results::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_download_results(
                    message.init_root::<plugin_capnp::download_results::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DownloadResults value".to_string(),
                    ));
                }
            }
        }
        128 => {
            let first = read_download_results_reply(
                reader.get_root::<plugin_capnp::download_results_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_download_results_reply(
                message.init_root::<plugin_capnp::download_results_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_download_results_reply(
                    again.get_root::<plugin_capnp::download_results_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_download_results_reply(
                    message.init_root::<plugin_capnp::download_results_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DownloadResultsReply value".to_string(),
                    ));
                }
            }
        }
        129 => {
            let first = read_metadata_file_record(
                reader.get_root::<plugin_capnp::metadata_file_record::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_record(
                message.init_root::<plugin_capnp::metadata_file_record::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_record(
                    again.get_root::<plugin_capnp::metadata_file_record::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_record(
                    message.init_root::<plugin_capnp::metadata_file_record::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileRecord value".to_string(),
                    ));
                }
            }
        }
        130 => {
            let first = read_metadata_file_parse_params(
                reader.get_root::<plugin_capnp::metadata_file_parse_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_parse_params(
                message.init_root::<plugin_capnp::metadata_file_parse_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_parse_params(
                    again.get_root::<plugin_capnp::metadata_file_parse_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_parse_params(
                    message.init_root::<plugin_capnp::metadata_file_parse_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileParseParams value".to_string(),
                    ));
                }
            }
        }
        131 => {
            let first = read_metadata_file_parsed(
                reader.get_root::<plugin_capnp::metadata_file_parsed::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_parsed(
                message.init_root::<plugin_capnp::metadata_file_parsed::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_parsed(
                    again.get_root::<plugin_capnp::metadata_file_parsed::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_parsed(
                    message.init_root::<plugin_capnp::metadata_file_parsed::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileParsed value".to_string(),
                    ));
                }
            }
        }
        132 => {
            let first = read_metadata_file_parse_reply(
                reader.get_root::<plugin_capnp::metadata_file_parse_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_parse_reply(
                message.init_root::<plugin_capnp::metadata_file_parse_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_parse_reply(
                    again.get_root::<plugin_capnp::metadata_file_parse_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_parse_reply(
                    message.init_root::<plugin_capnp::metadata_file_parse_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileParseReply value".to_string(),
                    ));
                }
            }
        }
        133 => {
            let first = read_metadata_audio_file(
                reader.get_root::<plugin_capnp::metadata_audio_file::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_audio_file(
                message.init_root::<plugin_capnp::metadata_audio_file::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_audio_file(
                    again.get_root::<plugin_capnp::metadata_audio_file::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_audio_file(
                    message.init_root::<plugin_capnp::metadata_audio_file::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataAudioFile value".to_string(),
                    ));
                }
            }
        }
        134 => {
            let first = read_metadata_file_render_params(
                reader.get_root::<plugin_capnp::metadata_file_render_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_render_params(
                message.init_root::<plugin_capnp::metadata_file_render_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_render_params(
                    again.get_root::<plugin_capnp::metadata_file_render_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_render_params(
                    message.init_root::<plugin_capnp::metadata_file_render_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileRenderParams value".to_string(),
                    ));
                }
            }
        }
        135 => {
            let first = read_metadata_file_rendered(
                reader.get_root::<plugin_capnp::metadata_file_rendered::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_rendered(
                message.init_root::<plugin_capnp::metadata_file_rendered::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_rendered(
                    again.get_root::<plugin_capnp::metadata_file_rendered::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_rendered(
                    message.init_root::<plugin_capnp::metadata_file_rendered::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileRendered value".to_string(),
                    ));
                }
            }
        }
        136 => {
            let first = read_metadata_file_render_reply(
                reader.get_root::<plugin_capnp::metadata_file_render_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_metadata_file_render_reply(
                message.init_root::<plugin_capnp::metadata_file_render_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_metadata_file_render_reply(
                    again.get_root::<plugin_capnp::metadata_file_render_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_metadata_file_render_reply(
                    message.init_root::<plugin_capnp::metadata_file_render_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded MetadataFileRenderReply value".to_string(),
                    ));
                }
            }
        }
        137 => {
            let first = read_notification_field(
                reader.get_root::<plugin_capnp::notification_field::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notification_field(
                message.init_root::<plugin_capnp::notification_field::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notification_field(
                    again.get_root::<plugin_capnp::notification_field::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notification_field(
                    message.init_root::<plugin_capnp::notification_field::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotificationField value".to_string(),
                    ));
                }
            }
        }
        138 => {
            let first = read_notification_message(
                reader.get_root::<plugin_capnp::notification_message::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notification_message(
                message.init_root::<plugin_capnp::notification_message::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notification_message(
                    again.get_root::<plugin_capnp::notification_message::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notification_message(
                    message.init_root::<plugin_capnp::notification_message::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotificationMessage value".to_string(),
                    ));
                }
            }
        }
        139 => {
            let first = read_notify_destination(
                reader.get_root::<plugin_capnp::notify_destination::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_destination(
                message.init_root::<plugin_capnp::notify_destination::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_destination(
                    again.get_root::<plugin_capnp::notify_destination::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_destination(
                    message.init_root::<plugin_capnp::notify_destination::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyDestination value".to_string(),
                    ));
                }
            }
        }
        140 => {
            let first = read_notify_send_params(
                reader.get_root::<plugin_capnp::notify_send_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_send_params(
                message.init_root::<plugin_capnp::notify_send_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_send_params(
                    again.get_root::<plugin_capnp::notify_send_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_send_params(
                    message.init_root::<plugin_capnp::notify_send_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifySendParams value".to_string(),
                    ));
                }
            }
        }
        141 => {
            let first =
                read_notify_sent(reader.get_root::<plugin_capnp::notify_sent::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_sent(
                message.init_root::<plugin_capnp::notify_sent::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_sent(again.get_root::<plugin_capnp::notify_sent::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_sent(
                    message.init_root::<plugin_capnp::notify_sent::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifySent value".to_string(),
                    ));
                }
            }
        }
        142 => {
            let first = read_notify_send_reply(
                reader.get_root::<plugin_capnp::notify_send_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_send_reply(
                message.init_root::<plugin_capnp::notify_send_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_send_reply(
                    again.get_root::<plugin_capnp::notify_send_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_send_reply(
                    message.init_root::<plugin_capnp::notify_send_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifySendReply value".to_string(),
                    ));
                }
            }
        }
        143 => {
            let first = read_notify_validate_params(
                reader.get_root::<plugin_capnp::notify_validate_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_validate_params(
                message.init_root::<plugin_capnp::notify_validate_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_validate_params(
                    again.get_root::<plugin_capnp::notify_validate_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_validate_params(
                    message.init_root::<plugin_capnp::notify_validate_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyValidateParams value".to_string(),
                    ));
                }
            }
        }
        144 => {
            let first = read_notify_validated(
                reader.get_root::<plugin_capnp::notify_validated::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_validated(
                message.init_root::<plugin_capnp::notify_validated::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_validated(
                    again.get_root::<plugin_capnp::notify_validated::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_validated(
                    message.init_root::<plugin_capnp::notify_validated::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyValidated value".to_string(),
                    ));
                }
            }
        }
        145 => {
            let first = read_notify_validate_reply(
                reader.get_root::<plugin_capnp::notify_validate_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_validate_reply(
                message.init_root::<plugin_capnp::notify_validate_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_validate_reply(
                    again.get_root::<plugin_capnp::notify_validate_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_validate_reply(
                    message.init_root::<plugin_capnp::notify_validate_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyValidateReply value".to_string(),
                    ));
                }
            }
        }
        146 => {
            let first = read_notify_deliverability_params(
                reader.get_root::<plugin_capnp::notify_deliverability_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_deliverability_params(
                message.init_root::<plugin_capnp::notify_deliverability_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_deliverability_params(
                    again.get_root::<plugin_capnp::notify_deliverability_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_deliverability_params(
                    message.init_root::<plugin_capnp::notify_deliverability_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyDeliverabilityParams value"
                            .to_string(),
                    ));
                }
            }
        }
        147 => {
            let first = read_notify_deliverability_check(
                reader.get_root::<plugin_capnp::notify_deliverability_check::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_deliverability_check(
                message.init_root::<plugin_capnp::notify_deliverability_check::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_deliverability_check(
                    again.get_root::<plugin_capnp::notify_deliverability_check::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_deliverability_check(
                    message.init_root::<plugin_capnp::notify_deliverability_check::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyDeliverabilityCheck value"
                            .to_string(),
                    ));
                }
            }
        }
        148 => {
            let first = read_notify_deliverability_advice(
                reader.get_root::<plugin_capnp::notify_deliverability_advice::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_deliverability_advice(
                message.init_root::<plugin_capnp::notify_deliverability_advice::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_deliverability_advice(
                    again.get_root::<plugin_capnp::notify_deliverability_advice::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_deliverability_advice(
                    message.init_root::<plugin_capnp::notify_deliverability_advice::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyDeliverabilityAdvice value"
                            .to_string(),
                    ));
                }
            }
        }
        149 => {
            let first = read_notify_deliverability_report(
                reader.get_root::<plugin_capnp::notify_deliverability_report::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_deliverability_report(
                message.init_root::<plugin_capnp::notify_deliverability_report::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_deliverability_report(
                    again.get_root::<plugin_capnp::notify_deliverability_report::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_deliverability_report(
                    message.init_root::<plugin_capnp::notify_deliverability_report::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyDeliverabilityReport value"
                            .to_string(),
                    ));
                }
            }
        }
        150 => {
            let first = read_notify_deliverability_reply(
                reader.get_root::<plugin_capnp::notify_deliverability_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_deliverability_reply(
                message.init_root::<plugin_capnp::notify_deliverability_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_deliverability_reply(
                    again.get_root::<plugin_capnp::notify_deliverability_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_deliverability_reply(
                    message.init_root::<plugin_capnp::notify_deliverability_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyDeliverabilityReply value"
                            .to_string(),
                    ));
                }
            }
        }
        151 => {
            let first = read_notify_raise_params(
                reader.get_root::<plugin_capnp::notify_raise_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_raise_params(
                message.init_root::<plugin_capnp::notify_raise_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_raise_params(
                    again.get_root::<plugin_capnp::notify_raise_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_raise_params(
                    message.init_root::<plugin_capnp::notify_raise_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyRaiseParams value".to_string(),
                    ));
                }
            }
        }
        152 => {
            let first =
                read_notify_raised(reader.get_root::<plugin_capnp::notify_raised::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_raised(
                message.init_root::<plugin_capnp::notify_raised::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_raised(again.get_root::<plugin_capnp::notify_raised::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_raised(
                    message.init_root::<plugin_capnp::notify_raised::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyRaised value".to_string(),
                    ));
                }
            }
        }
        153 => {
            let first = read_notify_raise_reply(
                reader.get_root::<plugin_capnp::notify_raise_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_notify_raise_reply(
                message.init_root::<plugin_capnp::notify_raise_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_notify_raise_reply(
                    again.get_root::<plugin_capnp::notify_raise_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_notify_raise_reply(
                    message.init_root::<plugin_capnp::notify_raise_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded NotifyRaiseReply value".to_string(),
                    ));
                }
            }
        }
        154 => {
            let first = read_ai_model(reader.get_root::<plugin_capnp::ai_model::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_model(
                message.init_root::<plugin_capnp::ai_model::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_model(again.get_root::<plugin_capnp::ai_model::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_model(
                    message.init_root::<plugin_capnp::ai_model::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiModel value".to_string(),
                    ));
                }
            }
        }
        155 => {
            let first =
                read_ai_model_list(reader.get_root::<plugin_capnp::ai_model_list::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_model_list(
                message.init_root::<plugin_capnp::ai_model_list::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_model_list(again.get_root::<plugin_capnp::ai_model_list::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_model_list(
                    message.init_root::<plugin_capnp::ai_model_list::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiModelList value".to_string(),
                    ));
                }
            }
        }
        156 => {
            let first = read_ai_models_reply(
                reader.get_root::<plugin_capnp::ai_models_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_models_reply(
                message.init_root::<plugin_capnp::ai_models_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_models_reply(again.get_root::<plugin_capnp::ai_models_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_models_reply(
                    message.init_root::<plugin_capnp::ai_models_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiModelsReply value".to_string(),
                    ));
                }
            }
        }
        157 => {
            let first =
                read_ai_embed_text(reader.get_root::<plugin_capnp::ai_embed_text::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_embed_text(
                message.init_root::<plugin_capnp::ai_embed_text::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_embed_text(again.get_root::<plugin_capnp::ai_embed_text::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_embed_text(
                    message.init_root::<plugin_capnp::ai_embed_text::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiEmbedText value".to_string(),
                    ));
                }
            }
        }
        158 => {
            let first = read_ai_text_embeddings_input(
                reader.get_root::<plugin_capnp::ai_text_embeddings_input::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_text_embeddings_input(
                message.init_root::<plugin_capnp::ai_text_embeddings_input::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_text_embeddings_input(
                    again.get_root::<plugin_capnp::ai_text_embeddings_input::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_text_embeddings_input(
                    message.init_root::<plugin_capnp::ai_text_embeddings_input::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiTextEmbeddingsInput value".to_string(),
                    ));
                }
            }
        }
        159 => {
            let first = read_ai_text_embeddings_output(
                reader.get_root::<plugin_capnp::ai_text_embeddings_output::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_text_embeddings_output(
                message.init_root::<plugin_capnp::ai_text_embeddings_output::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_text_embeddings_output(
                    again.get_root::<plugin_capnp::ai_text_embeddings_output::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_text_embeddings_output(
                    message.init_root::<plugin_capnp::ai_text_embeddings_output::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiTextEmbeddingsOutput value".to_string(),
                    ));
                }
            }
        }
        160 => {
            let first = read_ai_input(reader.get_root::<plugin_capnp::ai_input::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_input(
                message.init_root::<plugin_capnp::ai_input::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_input(again.get_root::<plugin_capnp::ai_input::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_input(
                    message.init_root::<plugin_capnp::ai_input::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiInput value".to_string(),
                    ));
                }
            }
        }
        161 => {
            let first = read_ai_output(reader.get_root::<plugin_capnp::ai_output::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_output(
                message.init_root::<plugin_capnp::ai_output::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_output(again.get_root::<plugin_capnp::ai_output::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_output(
                    message.init_root::<plugin_capnp::ai_output::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiOutput value".to_string(),
                    ));
                }
            }
        }
        162 => {
            let first =
                read_ai_run_params(reader.get_root::<plugin_capnp::ai_run_params::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_run_params(
                message.init_root::<plugin_capnp::ai_run_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_run_params(again.get_root::<plugin_capnp::ai_run_params::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_run_params(
                    message.init_root::<plugin_capnp::ai_run_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiRunParams value".to_string(),
                    ));
                }
            }
        }
        163 => {
            let first = read_ai_run_ok(reader.get_root::<plugin_capnp::ai_run_ok::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_run_ok(
                message.init_root::<plugin_capnp::ai_run_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_run_ok(again.get_root::<plugin_capnp::ai_run_ok::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_run_ok(
                    message.init_root::<plugin_capnp::ai_run_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiRunOk value".to_string(),
                    ));
                }
            }
        }
        164 => {
            let first =
                read_ai_run_reply(reader.get_root::<plugin_capnp::ai_run_reply::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_ai_run_reply(
                message.init_root::<plugin_capnp::ai_run_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ai_run_reply(again.get_root::<plugin_capnp::ai_run_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ai_run_reply(
                    message.init_root::<plugin_capnp::ai_run_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded AiRunReply value".to_string(),
                    ));
                }
            }
        }
        165 => {
            let first =
                read_socket_frame(reader.get_root::<plugin_capnp::socket_frame::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_frame(
                message.init_root::<plugin_capnp::socket_frame::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_frame(again.get_root::<plugin_capnp::socket_frame::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_frame(
                    message.init_root::<plugin_capnp::socket_frame::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketFrame value".to_string(),
                    ));
                }
            }
        }
        166 => {
            let first =
                read_socket_header(reader.get_root::<plugin_capnp::socket_header::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_header(
                message.init_root::<plugin_capnp::socket_header::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_header(again.get_root::<plugin_capnp::socket_header::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_header(
                    message.init_root::<plugin_capnp::socket_header::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketHeader value".to_string(),
                    ));
                }
            }
        }
        167 => {
            let first = read_socket_auto_response(
                reader.get_root::<plugin_capnp::socket_auto_response::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_auto_response(
                message.init_root::<plugin_capnp::socket_auto_response::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_auto_response(
                    again.get_root::<plugin_capnp::socket_auto_response::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_auto_response(
                    message.init_root::<plugin_capnp::socket_auto_response::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketAutoResponse value".to_string(),
                    ));
                }
            }
        }
        168 => {
            let first = read_socket_connect_request(
                reader.get_root::<plugin_capnp::socket_connect_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_connect_request(
                message.init_root::<plugin_capnp::socket_connect_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_connect_request(
                    again.get_root::<plugin_capnp::socket_connect_request::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_connect_request(
                    message.init_root::<plugin_capnp::socket_connect_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketConnectRequest value".to_string(),
                    ));
                }
            }
        }
        169 => {
            let first =
                read_socket_info(reader.get_root::<plugin_capnp::socket_info::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_info(
                message.init_root::<plugin_capnp::socket_info::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_info(again.get_root::<plugin_capnp::socket_info::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_info(
                    message.init_root::<plugin_capnp::socket_info::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketInfo value".to_string(),
                    ));
                }
            }
        }
        170 => {
            let first = read_socket_connect_reply(
                reader.get_root::<plugin_capnp::socket_connect_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_connect_reply(
                message.init_root::<plugin_capnp::socket_connect_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_connect_reply(
                    again.get_root::<plugin_capnp::socket_connect_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_connect_reply(
                    message.init_root::<plugin_capnp::socket_connect_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketConnectReply value".to_string(),
                    ));
                }
            }
        }
        171 => {
            let first =
                read_socket_list(reader.get_root::<plugin_capnp::socket_list::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_list(
                message.init_root::<plugin_capnp::socket_list::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_list(again.get_root::<plugin_capnp::socket_list::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_list(
                    message.init_root::<plugin_capnp::socket_list::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketList value".to_string(),
                    ));
                }
            }
        }
        172 => {
            let first = read_socket_list_reply(
                reader.get_root::<plugin_capnp::socket_list_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_list_reply(
                message.init_root::<plugin_capnp::socket_list_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_list_reply(
                    again.get_root::<plugin_capnp::socket_list_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_list_reply(
                    message.init_root::<plugin_capnp::socket_list_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketListReply value".to_string(),
                    ));
                }
            }
        }
        173 => {
            let first = read_socket_message_reply(
                reader.get_root::<plugin_capnp::socket_message_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_message_reply(
                message.init_root::<plugin_capnp::socket_message_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_message_reply(
                    again.get_root::<plugin_capnp::socket_message_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_message_reply(
                    message.init_root::<plugin_capnp::socket_message_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketMessageReply value".to_string(),
                    ));
                }
            }
        }
        174 => {
            let first = read_socket_message_ok(
                reader.get_root::<plugin_capnp::socket_message_ok::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_message_ok(
                message.init_root::<plugin_capnp::socket_message_ok::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_message_ok(
                    again.get_root::<plugin_capnp::socket_message_ok::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_message_ok(
                    message.init_root::<plugin_capnp::socket_message_ok::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketMessageOk value".to_string(),
                    ));
                }
            }
        }
        175 => {
            let first = read_socket_message(
                reader.get_root::<plugin_capnp::socket_message::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_message(
                message.init_root::<plugin_capnp::socket_message::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_message(again.get_root::<plugin_capnp::socket_message::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_message(
                    message.init_root::<plugin_capnp::socket_message::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketMessage value".to_string(),
                    ));
                }
            }
        }
        176 => {
            let first =
                read_socket_closed(reader.get_root::<plugin_capnp::socket_closed::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_socket_closed(
                message.init_root::<plugin_capnp::socket_closed::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_socket_closed(again.get_root::<plugin_capnp::socket_closed::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_socket_closed(
                    message.init_root::<plugin_capnp::socket_closed::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded SocketClosed value".to_string(),
                    ));
                }
            }
        }
        177 => {
            let first =
                read_origin_header(reader.get_root::<plugin_capnp::origin_header::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_origin_header(
                message.init_root::<plugin_capnp::origin_header::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_origin_header(again.get_root::<plugin_capnp::origin_header::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_origin_header(
                    message.init_root::<plugin_capnp::origin_header::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded OriginHeader value".to_string(),
                    ));
                }
            }
        }
        178 => {
            let first = read_origin_request(
                reader.get_root::<plugin_capnp::origin_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_origin_request(
                message.init_root::<plugin_capnp::origin_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_origin_request(again.get_root::<plugin_capnp::origin_request::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_origin_request(
                    message.init_root::<plugin_capnp::origin_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded OriginRequest value".to_string(),
                    ));
                }
            }
        }
        179 => {
            let first = read_origin_refusal(
                reader.get_root::<plugin_capnp::origin_refusal::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_origin_refusal(
                message.init_root::<plugin_capnp::origin_refusal::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_origin_refusal(again.get_root::<plugin_capnp::origin_refusal::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_origin_refusal(
                    message.init_root::<plugin_capnp::origin_refusal::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded OriginRefusal value".to_string(),
                    ));
                }
            }
        }
        180 => {
            let first = read_origin_connected(
                reader.get_root::<plugin_capnp::origin_connected::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_origin_connected(
                message.init_root::<plugin_capnp::origin_connected::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_origin_connected(
                    again.get_root::<plugin_capnp::origin_connected::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_origin_connected(
                    message.init_root::<plugin_capnp::origin_connected::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded OriginConnected value".to_string(),
                    ));
                }
            }
        }
        181 => {
            let first = read_origin_connect_reply(
                reader.get_root::<plugin_capnp::origin_connect_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_origin_connect_reply(
                message.init_root::<plugin_capnp::origin_connect_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_origin_connect_reply(
                    again.get_root::<plugin_capnp::origin_connect_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_origin_connect_reply(
                    message.init_root::<plugin_capnp::origin_connect_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded OriginConnectReply value".to_string(),
                    ));
                }
            }
        }
        182 => {
            let first = read_ingress_started(
                reader.get_root::<plugin_capnp::ingress_started::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ingress_started(
                message.init_root::<plugin_capnp::ingress_started::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ingress_started(again.get_root::<plugin_capnp::ingress_started::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ingress_started(
                    message.init_root::<plugin_capnp::ingress_started::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded IngressStarted value".to_string(),
                    ));
                }
            }
        }
        183 => {
            let first = read_ingress_start_reply(
                reader.get_root::<plugin_capnp::ingress_start_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ingress_start_reply(
                message.init_root::<plugin_capnp::ingress_start_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ingress_start_reply(
                    again.get_root::<plugin_capnp::ingress_start_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ingress_start_reply(
                    message.init_root::<plugin_capnp::ingress_start_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded IngressStartReply value".to_string(),
                    ));
                }
            }
        }
        184 => {
            let first =
                read_webhook_url(reader.get_root::<plugin_capnp::webhook_url::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_url(
                message.init_root::<plugin_capnp::webhook_url::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_url(again.get_root::<plugin_capnp::webhook_url::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_url(
                    message.init_root::<plugin_capnp::webhook_url::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookUrl value".to_string(),
                    ));
                }
            }
        }
        185 => {
            let first = read_webhook_url_reply(
                reader.get_root::<plugin_capnp::webhook_url_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_url_reply(
                message.init_root::<plugin_capnp::webhook_url_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_url_reply(
                    again.get_root::<plugin_capnp::webhook_url_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_url_reply(
                    message.init_root::<plugin_capnp::webhook_url_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookUrlReply value".to_string(),
                    ));
                }
            }
        }
        186 => {
            let first = read_webhook_pull_request(
                reader.get_root::<plugin_capnp::webhook_pull_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_pull_request(
                message.init_root::<plugin_capnp::webhook_pull_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_pull_request(
                    again.get_root::<plugin_capnp::webhook_pull_request::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_pull_request(
                    message.init_root::<plugin_capnp::webhook_pull_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookPullRequest value".to_string(),
                    ));
                }
            }
        }
        187 => {
            let first = read_webhook_header(
                reader.get_root::<plugin_capnp::webhook_header::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_header(
                message.init_root::<plugin_capnp::webhook_header::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_header(again.get_root::<plugin_capnp::webhook_header::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_header(
                    message.init_root::<plugin_capnp::webhook_header::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookHeader value".to_string(),
                    ));
                }
            }
        }
        188 => {
            let first = read_webhook_delivery(
                reader.get_root::<plugin_capnp::webhook_delivery::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_delivery(
                message.init_root::<plugin_capnp::webhook_delivery::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_delivery(
                    again.get_root::<plugin_capnp::webhook_delivery::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_delivery(
                    message.init_root::<plugin_capnp::webhook_delivery::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookDelivery value".to_string(),
                    ));
                }
            }
        }
        189 => {
            let first = read_webhook_pull_page(
                reader.get_root::<plugin_capnp::webhook_pull_page::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_pull_page(
                message.init_root::<plugin_capnp::webhook_pull_page::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_pull_page(
                    again.get_root::<plugin_capnp::webhook_pull_page::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_pull_page(
                    message.init_root::<plugin_capnp::webhook_pull_page::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookPullPage value".to_string(),
                    ));
                }
            }
        }
        190 => {
            let first = read_webhook_pull_reply(
                reader.get_root::<plugin_capnp::webhook_pull_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_pull_reply(
                message.init_root::<plugin_capnp::webhook_pull_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_pull_reply(
                    again.get_root::<plugin_capnp::webhook_pull_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_pull_reply(
                    message.init_root::<plugin_capnp::webhook_pull_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookPullReply value".to_string(),
                    ));
                }
            }
        }
        191 => {
            let first = read_ingress_health(
                reader.get_root::<plugin_capnp::ingress_health::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ingress_health(
                message.init_root::<plugin_capnp::ingress_health::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ingress_health(again.get_root::<plugin_capnp::ingress_health::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ingress_health(
                    message.init_root::<plugin_capnp::ingress_health::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded IngressHealth value".to_string(),
                    ));
                }
            }
        }
        192 => {
            let first = read_ingress_health_reply(
                reader.get_root::<plugin_capnp::ingress_health_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_ingress_health_reply(
                message.init_root::<plugin_capnp::ingress_health_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_ingress_health_reply(
                    again.get_root::<plugin_capnp::ingress_health_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_ingress_health_reply(
                    message.init_root::<plugin_capnp::ingress_health_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded IngressHealthReply value".to_string(),
                    ));
                }
            }
        }
        193 => {
            let first = read_webhook_ack_request(
                reader.get_root::<plugin_capnp::webhook_ack_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_ack_request(
                message.init_root::<plugin_capnp::webhook_ack_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_ack_request(
                    again.get_root::<plugin_capnp::webhook_ack_request::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_ack_request(
                    message.init_root::<plugin_capnp::webhook_ack_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookAckRequest value".to_string(),
                    ));
                }
            }
        }
        194 => {
            let first = read_webhook_delivered(
                reader.get_root::<plugin_capnp::webhook_delivered::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_webhook_delivered(
                message.init_root::<plugin_capnp::webhook_delivered::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_webhook_delivered(
                    again.get_root::<plugin_capnp::webhook_delivered::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_webhook_delivered(
                    message.init_root::<plugin_capnp::webhook_delivered::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded WebhookDelivered value".to_string(),
                    ));
                }
            }
        }
        195 => {
            let first = read_provision_grant(
                reader.get_root::<plugin_capnp::provision_grant::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_provision_grant(
                message.init_root::<plugin_capnp::provision_grant::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_provision_grant(again.get_root::<plugin_capnp::provision_grant::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_provision_grant(
                    message.init_root::<plugin_capnp::provision_grant::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ProvisionGrant value".to_string(),
                    ));
                }
            }
        }
        196 => {
            let first = read_provision_request(
                reader.get_root::<plugin_capnp::provision_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_provision_request(
                message.init_root::<plugin_capnp::provision_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_provision_request(
                    again.get_root::<plugin_capnp::provision_request::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_provision_request(
                    message.init_root::<plugin_capnp::provision_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ProvisionRequest value".to_string(),
                    ));
                }
            }
        }
        197 => {
            let first = read_provisioned_secret(
                reader.get_root::<plugin_capnp::provisioned_secret::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_provisioned_secret(
                message.init_root::<plugin_capnp::provisioned_secret::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_provisioned_secret(
                    again.get_root::<plugin_capnp::provisioned_secret::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_provisioned_secret(
                    message.init_root::<plugin_capnp::provisioned_secret::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ProvisionedSecret value".to_string(),
                    ));
                }
            }
        }
        198 => {
            let first =
                read_provisioned(reader.get_root::<plugin_capnp::provisioned::Reader<'_>>()?)?;
            let mut message = capnp::message::Builder::new_default();
            write_provisioned(
                message.init_root::<plugin_capnp::provisioned::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_provisioned(again.get_root::<plugin_capnp::provisioned::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_provisioned(
                    message.init_root::<plugin_capnp::provisioned::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded Provisioned value".to_string(),
                    ));
                }
            }
        }
        199 => {
            let first = read_provision_reply(
                reader.get_root::<plugin_capnp::provision_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_provision_reply(
                message.init_root::<plugin_capnp::provision_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_provision_reply(again.get_root::<plugin_capnp::provision_reply::Reader<'_>>()?)
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_provision_reply(
                    message.init_root::<plugin_capnp::provision_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ProvisionReply value".to_string(),
                    ));
                }
            }
        }
        200 => {
            let first = read_refresh_credentials_params(
                reader.get_root::<plugin_capnp::refresh_credentials_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_refresh_credentials_params(
                message.init_root::<plugin_capnp::refresh_credentials_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_refresh_credentials_params(
                    again.get_root::<plugin_capnp::refresh_credentials_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_refresh_credentials_params(
                    message.init_root::<plugin_capnp::refresh_credentials_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded RefreshCredentialsParams value".to_string(),
                    ));
                }
            }
        }
        201 => {
            let first = read_refresh_credentials_result(
                reader.get_root::<plugin_capnp::refresh_credentials_result::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_refresh_credentials_result(
                message.init_root::<plugin_capnp::refresh_credentials_result::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_refresh_credentials_result(
                    again.get_root::<plugin_capnp::refresh_credentials_result::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_refresh_credentials_result(
                    message.init_root::<plugin_capnp::refresh_credentials_result::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded RefreshCredentialsResult value".to_string(),
                    ));
                }
            }
        }
        202 => {
            let first = read_refresh_credentials_reply(
                reader.get_root::<plugin_capnp::refresh_credentials_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_refresh_credentials_reply(
                message.init_root::<plugin_capnp::refresh_credentials_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_refresh_credentials_reply(
                    again.get_root::<plugin_capnp::refresh_credentials_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_refresh_credentials_reply(
                    message.init_root::<plugin_capnp::refresh_credentials_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded RefreshCredentialsReply value".to_string(),
                    ));
                }
            }
        }
        203 => {
            let first = read_deprovision_request(
                reader.get_root::<plugin_capnp::deprovision_request::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_deprovision_request(
                message.init_root::<plugin_capnp::deprovision_request::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_deprovision_request(
                    again.get_root::<plugin_capnp::deprovision_request::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_deprovision_request(
                    message.init_root::<plugin_capnp::deprovision_request::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded DeprovisionRequest value".to_string(),
                    ));
                }
            }
        }
        204 => {
            let first = read_event_poll_params(
                reader.get_root::<plugin_capnp::event_poll_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_event_poll_params(
                message.init_root::<plugin_capnp::event_poll_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_event_poll_params(
                    again.get_root::<plugin_capnp::event_poll_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_event_poll_params(
                    message.init_root::<plugin_capnp::event_poll_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EventPollParams value".to_string(),
                    ));
                }
            }
        }
        205 => {
            let first = read_event_ack_params(
                reader.get_root::<plugin_capnp::event_ack_params::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_event_ack_params(
                message.init_root::<plugin_capnp::event_ack_params::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_event_ack_params(
                    again.get_root::<plugin_capnp::event_ack_params::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_event_ack_params(
                    message.init_root::<plugin_capnp::event_ack_params::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded EventAckParams value".to_string(),
                    ));
                }
            }
        }
        206 => {
            let first = read_observability_batch(
                reader.get_root::<plugin_capnp::observability_batch::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_batch(
                message.init_root::<plugin_capnp::observability_batch::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_batch(
                    again.get_root::<plugin_capnp::observability_batch::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_batch(
                    message.init_root::<plugin_capnp::observability_batch::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityBatch value".to_string(),
                    ));
                }
            }
        }
        207 => {
            let first = read_observability_partial(
                reader.get_root::<plugin_capnp::observability_partial::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_partial(
                message.init_root::<plugin_capnp::observability_partial::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_partial(
                    again.get_root::<plugin_capnp::observability_partial::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_partial(
                    message.init_root::<plugin_capnp::observability_partial::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityPartial value".to_string(),
                    ));
                }
            }
        }
        208 => {
            let first = read_observability_retry(
                reader.get_root::<plugin_capnp::observability_retry::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_retry(
                message.init_root::<plugin_capnp::observability_retry::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_retry(
                    again.get_root::<plugin_capnp::observability_retry::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_retry(
                    message.init_root::<plugin_capnp::observability_retry::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityRetry value".to_string(),
                    ));
                }
            }
        }
        209 => {
            let first = read_observability_outcome(
                reader.get_root::<plugin_capnp::observability_outcome::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_outcome(
                message.init_root::<plugin_capnp::observability_outcome::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_outcome(
                    again.get_root::<plugin_capnp::observability_outcome::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_outcome(
                    message.init_root::<plugin_capnp::observability_outcome::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityOutcome value".to_string(),
                    ));
                }
            }
        }
        210 => {
            let first = read_observability_reply(
                reader.get_root::<plugin_capnp::observability_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_reply(
                message.init_root::<plugin_capnp::observability_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_reply(
                    again.get_root::<plugin_capnp::observability_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_reply(
                    message.init_root::<plugin_capnp::observability_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityReply value".to_string(),
                    ));
                }
            }
        }
        211 => {
            let first = read_observability_query(
                reader.get_root::<plugin_capnp::observability_query::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_query(
                message.init_root::<plugin_capnp::observability_query::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_query(
                    again.get_root::<plugin_capnp::observability_query::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_query(
                    message.init_root::<plugin_capnp::observability_query::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityQuery value".to_string(),
                    ));
                }
            }
        }
        212 => {
            let first = read_observability_rows(
                reader.get_root::<plugin_capnp::observability_rows::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_rows(
                message.init_root::<plugin_capnp::observability_rows::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_rows(
                    again.get_root::<plugin_capnp::observability_rows::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_rows(
                    message.init_root::<plugin_capnp::observability_rows::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityRows value".to_string(),
                    ));
                }
            }
        }
        213 => {
            let first = read_observability_query_reply(
                reader.get_root::<plugin_capnp::observability_query_reply::Reader<'_>>()?,
            )?;
            let mut message = capnp::message::Builder::new_default();
            write_observability_query_reply(
                message.init_root::<plugin_capnp::observability_query_reply::Builder<'_>>(),
                &first,
            )
            .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
            let encoded = capnp::serialize::write_message_to_words(&message);
            let again = capnp::serialize::read_message(
                &mut std::io::Cursor::new(&encoded),
                capnp::message::ReaderOptions::new(),
            )
            .and_then(|again| {
                read_observability_query_reply(
                    again.get_root::<plugin_capnp::observability_query_reply::Reader<'_>>()?,
                )
            })
            .map_err(|err| RoundTripFailure::Codec(format!("re-decode failed: {err}")))?;
            if first != again {
                // `NaN != NaN`: the values still round-trip when they print
                // alike field by field AND re-encode to the same bytes. The
                // byte check also covers fields whose `Debug` redacts (credential
                // DTOs), which the rendering alone would hide.
                let mut message = capnp::message::Builder::new_default();
                write_observability_query_reply(
                    message.init_root::<plugin_capnp::observability_query_reply::Builder<'_>>(),
                    &again,
                )
                .map_err(|err| RoundTripFailure::Codec(format!("re-encode failed: {err}")))?;
                if format!("{first:?}") != format!("{again:?}")
                    || capnp::serialize::write_message_to_words(&message) != encoded
                {
                    // The values stay out of the message: a decoded DTO may carry
                    // credential fields, and the failing input is what a harness
                    // needs to reproduce the difference.
                    return Err(RoundTripFailure::Codec(
                        "round trip changed the decoded ObservabilityQueryReply value".to_string(),
                    ));
                }
            }
        }
        _ => {
            return Err(
                capnp::Error::failed(format!("unknown round-trip selector {selector}")).into(),
            )
        }
    }
    Ok(())
}
