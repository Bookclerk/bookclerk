//! `plugin.toml` types: manifest root and nested capability / workerd tables.
//!
//! These structs are the serde projection of the install descriptor. Unknown
//! keys are rejected (`deny_unknown_fields`) so typos fail at parse time.
//! Semantic rules that cannot be expressed in serde alone live in
//! [`PluginManifest::validate`]. Product narrative: `docs/plugins/README.md`.

use std::path::PathBuf;

use bookclerk_plugin_abi::{CliSchema, ConfigOption, SettingSpec, SettingsSchema};
pub use bookclerk_plugin_abi::{Entrypoint, EventConsumerSpec, PluginCapabilities};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Every entrypoint in declaration order (mirrors the Cap'n Proto enum).
pub const ALL_ENTRYPOINTS: [Entrypoint; 14] = [
    Entrypoint::Storefront,
    Entrypoint::Storage,
    Entrypoint::DatabaseAdapter,
    Entrypoint::RemoteLibrary,
    Entrypoint::Cli,
    Entrypoint::Oidc,
    Entrypoint::Metadata,
    Entrypoint::MediaDownload,
    Entrypoint::MetadataFiles,
    Entrypoint::Notifier,
    Entrypoint::Ingress,
    Entrypoint::Ai,
    Entrypoint::Provisioning,
    Entrypoint::ObservabilityDestination,
];

/// Entrypoints the host loads into their own registry (sources,
/// destinations, database adapters) rather than the integration registry.
///
/// Crons are rejected beside these, and job triggers beside them stay on
/// that registry's session instead of making the plugin an integration.
pub const REGISTRY_ENTRYPOINTS: [Entrypoint; 4] = [
    Entrypoint::Storefront,
    Entrypoint::Storage,
    Entrypoint::DatabaseAdapter,
    Entrypoint::Ingress,
];

/// Handler family an [`Entrypoint`] belongs to.
///
/// # Returns
///
/// The [`PluginFamily`] whose `config.toml` prefix and API group hold plugins
/// exporting this entrypoint.
#[must_use]
pub fn entrypoint_family(entrypoint: Entrypoint) -> PluginFamily {
    match entrypoint {
        Entrypoint::Storefront => PluginFamily::Source,
        Entrypoint::Storage => PluginFamily::Output,
        Entrypoint::DatabaseAdapter => PluginFamily::Database,
        Entrypoint::Ingress => PluginFamily::Ingress,
        Entrypoint::RemoteLibrary
        | Entrypoint::Cli
        | Entrypoint::Oidc
        | Entrypoint::Metadata
        | Entrypoint::MediaDownload
        | Entrypoint::MetadataFiles
        | Entrypoint::Notifier
        | Entrypoint::Ai
        | Entrypoint::Provisioning
        | Entrypoint::ObservabilityDestination => PluginFamily::Integration,
    }
}

/// Handler family — how the daemon, CLI, and UI group plugins and which
/// `config.toml` prefix holds their settings.
///
/// Derived from the exported [`Entrypoint`]s and declared triggers (see
/// [`PluginManifest::families`]); never written to `plugin.toml`. Wire values
/// are lowercase (`source`, `integration`, `output`, `database`, `ingress`,
/// `theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginFamily {
    /// Storefront / library source (`Storefront` entrypoint).
    Source,
    /// Event consumer, job runner, remote library, CLI, OIDC bridge,
    /// metadata provider, media downloader, metadata file dialects,
    /// notifier, model plugin, or observability destination.
    Integration,
    /// Destination / output backend (`Storage` entrypoint).
    Output,
    /// Library database backend (`DatabaseAdapter` entrypoint).
    Database,
    /// Public address provider (`Ingress` entrypoint): a relay or a
    /// dynamic DNS name for the library.
    Ingress,
    /// A look for the web app and email (`[theme]`, `runtime = "data"`):
    /// files the host reads, with no guest to run.
    Theme,
}

impl PluginFamily {
    /// Every family in settings-prefix priority order.
    pub const ALL: [Self; 6] = [
        Self::Database,
        Self::Source,
        Self::Output,
        Self::Ingress,
        Self::Integration,
        Self::Theme,
    ];

    /// Returns the lowercase wire name used in API paths and config prefixes.
    ///
    /// # Returns
    ///
    /// One of `"source"`, `"integration"`, `"output"`, `"database"`,
    /// `"ingress"`, or `"theme"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Integration => "integration",
            Self::Output => "output",
            Self::Database => "database",
            Self::Ingress => "ingress",
            Self::Theme => "theme",
        }
    }

    /// Parses a wire name produced by [`Self::as_str`].
    ///
    /// # Returns
    ///
    /// `Some(family)` for a known name; `None` otherwise.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == name)
    }
}

/// Guest runtime selection (`runtime` key in `plugin.toml`).
///
/// Defaults to [`PluginRuntimeKind::Native`] when omitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PluginRuntimeKind {
    /// OS binary speaking the Workers RPC ABI, spawned through `bookclerk-jail`.
    ///
    /// Requires a non-empty `command`. Must not declare
    /// `capabilities.network.domains` (fetch allowlists are workerd-only).
    /// Raw TCP uses `capabilities.network.tcp` via the Bookclerk socket
    /// capability; ambient `AF_INET` is not a grant.
    #[default]
    Native,
    /// Author modules loaded by first-party `bookclerk-workerd` (one jail +
    /// one isolate per plugin).
    ///
    /// Requires a `[workerd]` table. Outbound mode requires non-empty
    /// `capabilities.network.domains`.
    Workerd,
    /// Files only: the host reads them and never starts anything.
    ///
    /// Requires a `[theme]` table and allows nothing else that a guest
    /// would need (see [`PluginManifest::runs_guest`]).
    Data,
}

/// How a storefront's store credentials may be used from several
/// Bookclerk instances at once (`credentials` key in `plugin.toml`).
///
/// A person's store accounts follow them to every library and branch they
/// connect ("Accounts on every instance" in the library catalog network
/// ADR). Only the plugin knows whether its store tolerates one login being
/// refreshed in several places, so it declares it. Defaults to
/// [`CredentialSharing::SingleKeeper`], the choice that never logs a
/// person out, when the key is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSharing {
    /// Every instance may hold a copy of the account's secrets and
    /// refresh them on its own: the store neither rotates its refresh
    /// tokens on use nor caps the devices one login may register.
    Shareable,
    /// One instance at a time keeps the account's login fresh (its
    /// refresh keeper) and the others receive each new token from it.
    /// For stores that rotate refresh tokens on use or register one
    /// device per login (Audible).
    #[default]
    SingleKeeper,
}

impl CredentialSharing {
    /// The `plugin.toml` spelling (`shareable` or `single_keeper`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shareable => "shareable",
            Self::SingleKeeper => "single_keeper",
        }
    }
}

/// `[media]`: the work kinds and edition carriers a storefront or metadata
/// provider reports, and the carriers a storefront can download.
///
/// Spellings are the wire names (`book`, `podcast`; `audio`, `ebook`,
/// `print`). There is no default: a storefront or metadata provider
/// without this table, or with an empty `works` or `lists`, is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaManifest {
    /// Work kinds the plugin reports.
    #[serde(default)]
    pub works: Vec<bookclerk_plugin_abi::WorkKind>,
    /// Edition carriers the plugin reports in scans, catalog search and
    /// metadata records.
    #[serde(default)]
    pub lists: Vec<bookclerk_plugin_abi::MediaKind>,
    /// Edition carriers `fetchTitle` can deliver; a subset of `lists`.
    /// Storefronts only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fetches: Vec<bookclerk_plugin_abi::MediaKind>,
}

impl MediaManifest {
    /// The declaration in its wire shape, as `describe()` returns it.
    #[must_use]
    pub fn to_wire(&self) -> bookclerk_plugin_abi::MediaSupport {
        bookclerk_plugin_abi::MediaSupport {
            work_kinds: self.works.clone(),
            lists: self.lists.clone(),
            fetches: self.fetches.clone(),
        }
    }
}

/// Most labels each list of `[source_ids]` may hold.
pub const MAX_SOURCE_ID_LABELS: usize = 32;

/// `[source_ids]`: the sources whose own ids the plugin reports for a book
/// (`IdentifierScheme::SourceEdition` / `SourceWork`, values
/// `label:value`), by label.
///
/// Each label is a public catalogue's id, the same for everyone: never an
/// order, licence or account id. The host drops an id whose label the
/// plugin did not declare for its level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceIdsManifest {
    /// Labels whose ids name an edition.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editions: Vec<String>,
    /// Labels whose ids name a work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub works: Vec<String>,
}

impl SourceIdsManifest {
    /// Whether the plugin may report `id`: true for every scheme but the
    /// two of source ids, which need their label declared for their level.
    #[must_use]
    pub fn allows(&self, id: &bookclerk_plugin_abi::Identifier) -> bool {
        use bookclerk_plugin_abi::IdentifierScheme as Scheme;
        let labels = match id.scheme {
            Scheme::SourceEdition => &self.editions,
            Scheme::SourceWork => &self.works,
            Scheme::Isbn
            | Scheme::Asin
            | Scheme::OpenLibraryEdition
            | Scheme::OpenLibraryWork
            | Scheme::HardcoverBook
            | Scheme::HardcoverEdition
            | Scheme::CatalogEdition
            | Scheme::CatalogWork => return true,
        };
        bookclerk_plugin_abi::source_ids::source_label(&id.value)
            .is_some_and(|label| labels.iter().any(|l| l == label))
    }

    /// Checks the labels, without the plugin's entrypoints
    /// ([`PluginManifest`] checks those).
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when both lists are empty, a list is too
    /// long or repeats a label, or a label is reserved or has another form.
    pub fn validate(&self) -> Result<()> {
        use bookclerk_plugin_abi::source_ids::{has_label_form, RESERVED_SOURCE_LABELS};
        if self.editions.is_empty() && self.works.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[source_ids]` names no label in `editions` or `works`",
            ));
        }
        for (field, labels) in [("editions", &self.editions), ("works", &self.works)] {
            if labels.len() > MAX_SOURCE_ID_LABELS {
                return Err(Error::message(format!(
                    "plugin.toml: `[source_ids].{field}` lists {} labels; max is {MAX_SOURCE_ID_LABELS}",
                    labels.len()
                )));
            }
            let mut seen = std::collections::BTreeSet::new();
            for label in labels {
                if !has_label_form(label) {
                    return Err(Error::message(format!(
                        "plugin.toml: `[source_ids].{field}` label `{label}` is not 1 to 64 lower-case letters, digits, `-` or `_`"
                    )));
                }
                if RESERVED_SOURCE_LABELS.contains(&label.as_str()) {
                    return Err(Error::message(format!(
                        "plugin.toml: `[source_ids].{field}` label `{label}` is reserved; use its identifier scheme"
                    )));
                }
                if !seen.insert(label) {
                    return Err(Error::message(format!(
                        "plugin.toml: `[source_ids].{field}` lists `{label}` twice"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Most downloads a day `[acquire].downloads_per_day` may declare.
pub const MAX_DOWNLOADS_PER_DAY: i64 = 10_000;

/// Longest gap between downloads `[acquire].min_gap_seconds` may declare
/// (one day).
pub const MAX_MIN_GAP_SECONDS: i64 = 86_400;

/// Longest cool-down `[acquire].cooldown_seconds` may declare (one week).
pub const MAX_COOLDOWN_SECONDS: i64 = 604_800;

/// `[acquire]`: how fast the host may download from one store account of
/// this storefront when it starts the downloads itself.
///
/// Stores rarely publish their limits and throttle after the fact, so a
/// storefront declares a safe pace here and the host keeps every automatic
/// download (auto-acquire, quality upgrades, acquire-all, requests from
/// other libraries) under it. Every field is optional: a missing
/// `downloads_per_day` means no daily budget, a missing `min_gap_seconds`
/// no gap, and a missing `cooldown_seconds` the host's one-hour default.
/// Only a plugin with the `storefront` entrypoint may declare the table.
///
/// The fields are signed so a negative value reaches validation and gets
/// the same message in every author tool, rather than a parser error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquireManifest {
    /// Downloads allowed per store account in any rolling 24 hours, from 1
    /// to [`MAX_DOWNLOADS_PER_DAY`]; `None` for no daily budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads_per_day: Option<i64>,
    /// Seconds between the start of two downloads on one store account,
    /// from 0 to [`MAX_MIN_GAP_SECONDS`]; `None` for no gap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_gap_seconds: Option<i64>,
    /// Seconds automatic downloads on an account pause after the store
    /// answers `rateLimited` without saying how long, from 1 to
    /// [`MAX_COOLDOWN_SECONDS`]; `None` for the host default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_seconds: Option<i64>,
}

impl AcquireManifest {
    /// Checks each declared value against its range.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] naming the first field outside its range.
    pub fn validate(&self) -> Result<()> {
        let checks = [
            (
                "downloads_per_day",
                self.downloads_per_day,
                1,
                MAX_DOWNLOADS_PER_DAY,
            ),
            (
                "min_gap_seconds",
                self.min_gap_seconds,
                0,
                MAX_MIN_GAP_SECONDS,
            ),
            (
                "cooldown_seconds",
                self.cooldown_seconds,
                1,
                MAX_COOLDOWN_SECONDS,
            ),
        ];
        for (field, value, min, max) in checks {
            if let Some(value) = value {
                if !(min..=max).contains(&value) {
                    return Err(Error::message(format!(
                        "plugin.toml: `[acquire].{field}` must be between {min} and {max}"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Most units a day `[metadata].units_per_day` may declare.
pub const MAX_METADATA_UNITS_PER_DAY: i64 = 10_000_000;

/// Most units one call may cost in `[metadata.call_units]`.
pub const MAX_METADATA_CALL_UNITS: i64 = 1_000;

/// Share of the daily units the host spends on lookups when
/// `[metadata].daily_share_percent` is not declared.
pub const DEFAULT_METADATA_DAILY_SHARE_PERCENT: i64 = 40;

/// Which account a metadata provider's calls act as (`[metadata].account`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataAccountUse {
    /// Every call carries the sealed credential of the account the
    /// instance's `type = "account"` setting names (`credential` on the
    /// metadata params), so the service answers as that account.
    Lookup,
}

/// Units one metadata call costs, per method (`[metadata.call_units]`).
///
/// A method left out costs one unit. The host charges the declared cost
/// before it asks the provider, so a call that the service counts as
/// several requests (a query that names several top-level fields) is
/// charged as several.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataCallUnits {
    /// Units of one `lookup`, from 0 to [`MAX_METADATA_CALL_UNITS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup: Option<i64>,
    /// Units of one `search`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<i64>,
    /// Units of one `chapters`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapters: Option<i64>,
    /// Units of one `editions`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editions: Option<i64>,
}

/// `[metadata]`: how a metadata provider's calls reach its service.
///
/// Optional, and only for a plugin with the `metadata` entrypoint. A
/// provider whose service wants a signed-in account declares
/// `account = "lookup"` together with a `type = "account"` setting and the
/// `storefront` entrypoint (the account is one the plugin connects through
/// its sign-in). A service that limits each account to a number of
/// requests a day declares `units_per_day`; the host then keeps its own
/// ledger per account and UTC day, and spends at most
/// `daily_share_percent` of the units on lookups, leaving the rest for the
/// account's other uses.
///
/// The fields are signed so a negative value reaches validation and gets
/// the same message in every author tool, rather than a parser error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataManifest {
    /// Which account the provider's calls act as; `None` for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<MetadataAccountUse>,
    /// Units the service allows one account per UTC day, from 1 to
    /// [`MAX_METADATA_UNITS_PER_DAY`]; `None` for no budget. Needs
    /// `account`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units_per_day: Option<i64>,
    /// Percent of `units_per_day` the host may spend on lookups, from 1 to
    /// 100; `None` for [`DEFAULT_METADATA_DAILY_SHARE_PERCENT`]. Needs
    /// `units_per_day`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_share_percent: Option<i64>,
    /// Units each call costs; needs `units_per_day`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_units: Option<MetadataCallUnits>,
}

/// A metadata provider method, for its declared cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetadataMethod {
    /// `lookup`.
    Lookup,
    /// `search`.
    Search,
    /// `chapters`.
    Chapters,
    /// `editions`.
    Editions,
}

impl MetadataMethod {
    /// Wire / manifest name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lookup => "lookup",
            Self::Search => "search",
            Self::Chapters => "chapters",
            Self::Editions => "editions",
        }
    }
}

/// One account's daily lookup budget, from a validated [`MetadataManifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataBudget {
    /// Units the host may spend on lookups per account and UTC day:
    /// `units_per_day` times the daily share, at least one.
    pub units_per_day: u64,
    /// Units per call, by method (one when undeclared).
    pub call_units: MetadataCallUnits,
}

impl MetadataBudget {
    /// Units one call of `method` costs.
    #[must_use]
    pub fn cost(&self, method: MetadataMethod) -> u64 {
        let declared = match method {
            MetadataMethod::Lookup => self.call_units.lookup,
            MetadataMethod::Search => self.call_units.search,
            MetadataMethod::Chapters => self.call_units.chapters,
            MetadataMethod::Editions => self.call_units.editions,
        };
        declared.map_or(1, |units| u64::try_from(units).unwrap_or(0))
    }
}

impl MetadataManifest {
    /// The daily lookup budget, when `units_per_day` is declared.
    #[must_use]
    pub fn budget(&self) -> Option<MetadataBudget> {
        let per_day = u64::try_from(self.units_per_day?).ok()?;
        let share = u64::try_from(
            self.daily_share_percent
                .unwrap_or(DEFAULT_METADATA_DAILY_SHARE_PERCENT),
        )
        .ok()?;
        Some(MetadataBudget {
            units_per_day: (per_day.saturating_mul(share) / 100).max(1),
            call_units: self.call_units.clone().unwrap_or_default(),
        })
    }

    /// Checks each declared value and what it needs, without the plugin's
    /// entrypoints and settings ([`PluginManifest`] checks those).
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] naming the first field that is out of its
    /// range or declared without the field it needs.
    pub fn validate(&self) -> Result<()> {
        if let Some(units) = self.units_per_day {
            if self.account.is_none() {
                return Err(Error::message(
                    "plugin.toml: `[metadata].units_per_day` needs `account`",
                ));
            }
            if !(1..=MAX_METADATA_UNITS_PER_DAY).contains(&units) {
                return Err(Error::message(format!(
                    "plugin.toml: `[metadata].units_per_day` must be between 1 and {MAX_METADATA_UNITS_PER_DAY}"
                )));
            }
        }
        if let Some(share) = self.daily_share_percent {
            if self.units_per_day.is_none() {
                return Err(Error::message(
                    "plugin.toml: `[metadata].daily_share_percent` needs `units_per_day`",
                ));
            }
            if !(1..=100).contains(&share) {
                return Err(Error::message(
                    "plugin.toml: `[metadata].daily_share_percent` must be between 1 and 100",
                ));
            }
        }
        if let Some(units) = &self.call_units {
            if self.units_per_day.is_none() {
                return Err(Error::message(
                    "plugin.toml: `[metadata.call_units]` needs `units_per_day`",
                ));
            }
            for (field, value) in [
                ("lookup", units.lookup),
                ("search", units.search),
                ("chapters", units.chapters),
                ("editions", units.editions),
            ] {
                if let Some(value) = value {
                    if !(0..=MAX_METADATA_CALL_UNITS).contains(&value) {
                        return Err(Error::message(format!(
                            "plugin.toml: `[metadata.call_units].{field}` must be between 0 and {MAX_METADATA_CALL_UNITS}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

/// `[ingress]`: how an `ingress` plugin gives the library its public
/// address. Required for that entrypoint and forbidden without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngressManifest {
    /// Whether requests arrive through `ORIGIN` or straight at the daemon.
    pub kind: IngressKind,
}

/// How public requests reach the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IngressKind {
    /// The provider holds the public address and relays each request to the
    /// plugin, which hands it to the library through the `ORIGIN` binding.
    Relay,
    /// The public address points at the daemon itself (port mapping or
    /// dynamic DNS); the plugin only keeps the address current and never
    /// receives `ORIGIN`.
    Direct,
}

impl IngressKind {
    /// The `plugin.toml` spelling: `"relay"` or `"direct"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Relay => "relay",
            Self::Direct => "direct",
        }
    }
}

/// Longest `[provisioning].token_url`, in bytes.
pub const MAX_PROVISIONING_TOKEN_URL_BYTES: usize = 2048;

/// Most `[provisioning].token_permissions` lines.
pub const MAX_PROVISIONING_PERMISSIONS: usize = 16;

/// Longest `[provisioning].token_permissions` line, in characters.
pub const MAX_PROVISIONING_PERMISSION_CHARS: usize = 120;

/// `[provisioning]`: the guided setup a `provisioning` plugin offers.
/// Required for that entrypoint and forbidden without it.
///
/// The setup screen is built from this table alone: what to ask the
/// operator (`inputs`), which grant to collect (`grants`, with
/// `token_url` and `token_permissions` for a pasted token), and which
/// settings the plugin may write back (`outputs`). The host refuses any
/// other key in the plugin's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvisioningManifest {
    /// The provider the grant is for, lowercase (`cloudflare`); the shared
    /// account-linking screen groups plugins by it.
    pub provider: String,
    /// The grants the plugin accepts; never empty.
    pub grants: Vec<ProvisionGrantType>,
    /// Where the operator creates a token at the provider (`https://`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
    /// The permissions a pasted token needs, one line each, shown on the
    /// setup screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_permissions: Vec<String>,
    /// Non-secret setting keys the screen asks for before running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// Setting keys, secret or not, the plugin may write; never empty.
    pub outputs: Vec<String>,
    /// Whether the plugin can remove what it created (`deprovision`), which
    /// the host offers before the instance is deleted.
    #[serde(default)]
    pub deprovision: bool,
}

/// A grant a guided setup accepts (`[provisioning].grants`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvisionGrantType {
    /// An API token the operator creates at the provider and pastes.
    ApiToken,
}

impl ProvisionGrantType {
    /// The `plugin.toml` spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiToken => "api_token",
        }
    }
}

/// Smallest `[observability].max_batch_bytes`, in bytes.
pub const MIN_OBSERVABILITY_BATCH_BYTES: u32 = 64 * 1024;

/// Most `[observability].max_batch_records`.
pub const MAX_OBSERVABILITY_BATCH_RECORDS: u32 = 100_000;

/// Smallest `[observability].max_record_bytes`, in bytes.
pub const MIN_OBSERVABILITY_RECORD_BYTES: u32 = 1024;

/// Longest `[observability].flush_interval`, in seconds.
pub const MAX_OBSERVABILITY_FLUSH_SECONDS: u32 = 60;

/// One of the observability signals (`[observability].signals`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservabilitySignalKind {
    /// Log records: invocation logs, custom logs and errors.
    Logs,
    /// Spans.
    Traces,
    /// Metric data points.
    Metrics,
    /// Plugins' custom data points as written (`[[metrics.datasets]]`),
    /// unaggregated; only a local store (`store = true`) carries them.
    DataPoints,
    /// Finished units of work with their logs and exceptions, for a tail
    /// consumer (the settings' `tail_consumers`); never a local store.
    Tail,
}

impl ObservabilitySignalKind {
    /// Every signal, in the order the settings document lists them.
    pub const ALL: [Self; 5] = [
        Self::Logs,
        Self::Traces,
        Self::Metrics,
        Self::DataPoints,
        Self::Tail,
    ];

    /// The `plugin.toml` and settings spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Traces => "traces",
            Self::Metrics => "metrics",
            Self::DataPoints => "data_points",
            Self::Tail => "tail",
        }
    }
}

/// How a destination wants its batches encoded
/// (`[observability].encoding`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservabilityEncodingKind {
    /// OTLP/HTTP JSON, as Cloudflare destinations send (the default).
    #[default]
    OtlpJson,
    /// OTLP/HTTP binary protobuf.
    OtlpProtobuf,
    /// Bookclerk's records document: logs as plain JSON records mirroring
    /// the OTLP log data model, for destinations that speak another
    /// protocol (Loki, Splunk HEC, syslog, GELF). Logs only.
    Records,
}

impl ObservabilityEncodingKind {
    /// The `plugin.toml` spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OtlpJson => "otlp-json",
            Self::OtlpProtobuf => "otlp-protobuf",
            Self::Records => "records",
        }
    }
}

/// Temporality a destination wants its metric sums and histograms in
/// (`[observability].temporality`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemporalityKind {
    /// Totals since the process started (the default, as most OTLP
    /// backends expect).
    #[default]
    Cumulative,
    /// Totals since the previous collection.
    Delta,
}

impl TemporalityKind {
    /// The `plugin.toml` and settings spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cumulative => "cumulative",
            Self::Delta => "delta",
        }
    }
}

/// Buckets a destination wants its metric histograms in
/// (`[observability].histograms`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistogramKind {
    /// Buckets with fixed bounds the host chooses per metric (the default,
    /// which every OTLP backend reads).
    #[default]
    Explicit,
    /// OpenTelemetry's base-2 exponential buckets, whose resolution follows
    /// the values.
    Exponential,
}

impl HistogramKind {
    /// True for the default, which serialized manifests leave out.
    #[must_use]
    pub fn is_explicit(&self) -> bool {
        matches!(self, Self::Explicit)
    }
}

/// Default `[observability].max_batch_bytes`: the ABI's cap, 480 KiB.
fn default_observability_batch_bytes() -> u32 {
    bookclerk_plugin_abi::MAX_OBSERVABILITY_BATCH_BYTES
}

/// Default `[observability].max_batch_records`.
fn default_observability_batch_records() -> u32 {
    10_000
}

/// Default `[observability].max_record_bytes`: 256 KiB.
fn default_observability_record_bytes() -> u32 {
    256 * 1024
}

/// Default `[observability].flush_interval`, in seconds.
fn default_observability_flush_seconds() -> u32 {
    10
}

/// `[observability]`: what an `observabilityDestination` plugin carries and
/// how it wants its batches. Required for that entrypoint and forbidden
/// without it.
///
/// The host batches from this table alone, so a sleeping destination is
/// started only when a batch is ready for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservabilityManifest {
    /// The signals the plugin sends; never empty, each once.
    pub signals: Vec<ObservabilitySignalKind>,
    /// How batch bodies are encoded.
    #[serde(default)]
    pub encoding: ObservabilityEncodingKind,
    /// The temporality the plugin wants by default for metrics; the
    /// settings document may choose another per destination.
    #[serde(default)]
    pub temporality: TemporalityKind,
    /// The buckets the plugin wants metric histograms in.
    #[serde(default, skip_serializing_if = "HistogramKind::is_explicit")]
    pub histograms: HistogramKind,
    /// Largest batch body, in bytes: between
    /// [`MIN_OBSERVABILITY_BATCH_BYTES`] and the ABI's 480 KiB cap.
    #[serde(default = "default_observability_batch_bytes")]
    pub max_batch_bytes: u32,
    /// Most records in one batch: 1 to
    /// [`MAX_OBSERVABILITY_BATCH_RECORDS`].
    #[serde(default = "default_observability_batch_records")]
    pub max_batch_records: u32,
    /// Largest single record, in bytes; a larger one is dropped and
    /// counted. Between [`MIN_OBSERVABILITY_RECORD_BYTES`] and
    /// `max_batch_bytes`.
    #[serde(default = "default_observability_record_bytes")]
    pub max_record_bytes: u32,
    /// Longest a record waits before its batch is sent, in seconds: 1 to
    /// [`MAX_OBSERVABILITY_FLUSH_SECONDS`].
    #[serde(default = "default_observability_flush_seconds")]
    pub flush_interval: u32,
    /// Whether the plugin is a local store: the host routes every signal
    /// whose `persist` setting is on to it (without naming it in the
    /// settings document) and sends it observability queries. A store
    /// binds at least one bucket and reaches no network.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub store: bool,
}

impl ObservabilityManifest {
    /// Whether the plugin sends `signal`.
    #[must_use]
    pub fn sends(&self, signal: ObservabilitySignalKind) -> bool {
        self.signals.contains(&signal)
    }
}

/// `[metadata_files]`: the metadata file dialects a `metadataFiles` plugin
/// implements. Required for that entrypoint and forbidden without it.
///
/// The host routes a file to a dialect from this table alone, so a
/// sleeping plugin is started only when a file it reads turns up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataFilesManifest {
    /// One row per dialect (`[[metadata_files.dialects]]`); never empty.
    #[serde(default)]
    pub dialects: Vec<MetadataFileDialectManifest>,
}

/// One `[[metadata_files.dialects]]` row: a file format the plugin reads,
/// and writes when `writes` is true.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataFileDialectManifest {
    /// Dialect id (`[a-z][a-z0-9_]{0,63}`), unique within the plugin; the
    /// host passes it back in `parse` and `render`.
    pub id: String,
    /// Name shown in settings and on a book's files list.
    pub name: String,
    /// Exact file names the dialect reads (`metadata.json`), compared
    /// without ASCII case. An exact name wins over a suffix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_names: Vec<String>,
    /// File name endings the dialect reads (`.opf`, `.metadata.json`),
    /// compared without ASCII case. Each starts with `.`; the longest match
    /// wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suffixes: Vec<String>,
    /// Fields the format carries (wire names such as `title`,
    /// `publishedAt`); never empty.
    #[serde(default)]
    pub fields: Vec<bookclerk_plugin_abi::MetadataField>,
    /// Credit roles the format carries; required exactly when `fields`
    /// names `credits`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credit_roles: Vec<bookclerk_plugin_abi::CreditRole>,
    /// Whether the dialect also writes files (`render`). Read-only formats,
    /// such as a store's catalog JSON, leave it false.
    #[serde(default)]
    pub writes: bool,
}

impl MetadataFileDialectManifest {
    /// The row as the host's record checks take it.
    ///
    /// # Returns
    ///
    /// The dialect's id, fields, credit roles and write flag.
    #[must_use]
    pub fn to_dialect(&self) -> bookclerk_plugin_abi::MetadataFileDialect {
        bookclerk_plugin_abi::MetadataFileDialect {
            id: self.id.clone(),
            fields: self.fields.clone(),
            credit_roles: self.credit_roles.clone(),
            writes: self.writes,
        }
    }
}

/// Kind of destination a notifier sends to (`[notifier].destinations`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifierDestination {
    /// A library channel the instance's own settings name (a Slack
    /// webhook, a PagerDuty service), which administrators route to.
    Channel,
    /// A patron's own address on the service (an email address, a
    /// Telegram chat), described by `[[notifier.address_fields]]`.
    Personal,
}

/// Body format a notifier renders (`[notifier].formats`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifierFormat {
    /// Plain text; every notifier takes it.
    Text,
    /// Markdown, for chat services.
    Markdown,
    /// Minimal HTML, for email.
    Html,
}

/// Most `[[notifier.address_fields]]` rows; the same as the most keys an
/// address document may carry.
pub const MAX_NOTIFIER_ADDRESS_FIELDS: usize =
    bookclerk_plugin_abi::notifications::MAX_NOTIFY_ADDRESS_KEYS;

/// Most `[[notifications.types]]` rows one plugin may declare.
pub const MAX_NOTIFICATION_TYPES: usize = 64;

/// `[notifier]`: what a `notifier` plugin can carry. Required for that
/// entrypoint and forbidden without it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifierManifest {
    /// Destination kinds the plugin sends to; never empty.
    #[serde(default)]
    pub destinations: Vec<NotifierDestination>,
    /// Whether administrators may mark an instance for account mail
    /// (invites, password resets). Needs a `personal` destination with an
    /// `email` address field.
    #[serde(default)]
    pub account_mail: bool,
    /// Whether the plugin implements `Notifier.checkDeliverability`, so the
    /// instance's settings offer the operator a deliverability check.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deliverability_check: bool,
    /// What the plugin can report about a message after its service accepted
    /// it, through `NOTIFY.report`. Empty for a service that says nothing
    /// more (plain SMTP), so its messages stay "accepted", never
    /// "delivered".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delivery_reports: Vec<bookclerk_plugin_abi::NotifyReportKind>,
    /// Body formats the plugin renders; must include `text`.
    #[serde(default = "default_notifier_formats")]
    pub formats: Vec<NotifierFormat>,
    /// Fields a personal destination's address holds; required exactly
    /// when `destinations` names `personal`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub address_fields: Vec<NotifierAddressField>,
}

/// Default `[notifier].formats`: plain text only.
fn default_notifier_formats() -> Vec<NotifierFormat> {
    vec![NotifierFormat::Text]
}

impl NotifierManifest {
    /// Whether the plugin sends to `kind`.
    #[must_use]
    pub fn sends_to(&self, kind: NotifierDestination) -> bool {
        self.destinations.contains(&kind)
    }

    /// The address fields as the host's address checks take them.
    ///
    /// # Returns
    ///
    /// One rule per `[[notifier.address_fields]]` row.
    #[must_use]
    pub fn address_rules(&self) -> Vec<bookclerk_plugin_abi::notifications::AddressFieldRule> {
        self.address_fields
            .iter()
            .map(
                |field| bookclerk_plugin_abi::notifications::AddressFieldRule {
                    key: field.key.clone(),
                    required: field.required,
                },
            )
            .collect()
    }
}

/// One `[[notifier.address_fields]]` row: a value a patron enters to
/// receive notifications on this service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifierAddressField {
    /// Key in the address document (`[a-z][a-z0-9_]{0,63}`).
    pub key: String,
    /// Label shown on the patron's form.
    pub label: String,
    /// Whether a destination must carry it.
    #[serde(default)]
    pub required: bool,
    /// Whether the value is a secret (a push subscription key): shown
    /// masked and never logged.
    #[serde(default)]
    pub secret: bool,
}

/// `[notifications]`: the notification types a plugin raises through its
/// `NOTIFY` binding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationsManifest {
    /// One row per type (`[[notifications.types]]`).
    #[serde(default)]
    pub types: Vec<NotificationTypeManifest>,
}

impl NotificationsManifest {
    /// Whether no type is declared (the table is then omitted).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.types.is_empty()
    }
}

/// One `[[notifications.types]]` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationTypeManifest {
    /// Type id (`[a-z][a-z0-9_]{0,63}`), unique within the plugin; routed
    /// as `<plugin id>:<id>`.
    pub id: String,
    /// Who it is for: `operational` or `patron` (`account` is the host's).
    pub audience: bookclerk_plugin_abi::NotificationAudience,
    /// Default severity (`info`, `warning`, `critical`).
    #[serde(default)]
    pub severity: bookclerk_plugin_abi::NotificationSeverity,
    /// Title administrators and patrons see in the routing matrix and on
    /// each notification.
    pub title: String,
}

/// `[ai]`: the model tasks a plugin serves on its `ai` entrypoint and the
/// tasks it calls through its `AI` binding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiManifest {
    /// Tasks the plugin's models perform (`serves = ["textEmbeddings"]`).
    /// Required, and never empty, for a plugin with the `ai` entrypoint;
    /// forbidden without it. The plugin may list only models of these
    /// tasks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub serves: Vec<bookclerk_plugin_abi::AiTask>,
    /// Tasks the plugin runs through `AI` (`calls = ["textEmbeddings"]`).
    /// The operator approves them like any capability; a plugin that
    /// lists none has no `AI` binding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<bookclerk_plugin_abi::AiTask>,
}

impl AiManifest {
    /// Whether neither list names a task (the table is then omitted).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.serves.is_empty() && self.calls.is_empty()
    }
}

/// Hosts of chat, push and email services that notifier plugins talk to.
/// A plugin that is not a notifier but asks for one of these is flagged:
/// its consent screen says it can send messages outside Bookclerk.
pub const KNOWN_NOTIFICATION_HOSTS: &[&str] = &[
    "discord.com",
    "discordapp.com",
    "hooks.slack.com",
    "slack.com",
    "api.telegram.org",
    "events.pagerduty.com",
    "events.eu.pagerduty.com",
    "api.opsgenie.com",
    "ntfy.sh",
    "api.pushover.net",
    "api.postmarkapp.com",
    "api.resend.com",
    "api.sendgrid.com",
    "api.mailgun.net",
    "api.eu.mailgun.net",
    "webhook.office.com",
    "fcm.googleapis.com",
    "updates.push.services.mozilla.com",
    "web.push.apple.com",
];

/// TCP ports of mail submission and relay (SMTP 25, SMTPS 465,
/// submission 587); a non-notifier asking for them is flagged too.
pub const SMTP_PORTS: [u16; 3] = [25, 465, 587];

/// Whether a declared or granted network host (exact, `*.` wildcard, or
/// [`crate::ANY_PUBLIC_HOST`]) reaches one of [`KNOWN_NOTIFICATION_HOSTS`].
///
/// # Arguments
///
/// * `declared` - The host as `plugin.toml` or a grant names it.
///
/// # Returns
///
/// True when a request to a known notification service would pass it.
#[must_use]
pub fn reaches_notification_host(declared: &str) -> bool {
    let declared = declared.trim().to_ascii_lowercase();
    if declared == crate::ANY_PUBLIC_HOST {
        return true;
    }
    let wildcard = declared.strip_prefix("*.");
    KNOWN_NOTIFICATION_HOSTS.iter().any(|known| match wildcard {
        // `*.slack.com` reaches `hooks.slack.com` and `slack.com` alike.
        Some(base) => *known == base || known.ends_with(&format!(".{base}")),
        None => declared == *known || declared.ends_with(&format!(".{known}")),
    })
}

/// Whether `name` is printable ASCII naming one file with no folder.
fn is_ascii_file_name(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        && bookclerk_plugin_abi::metadata_files::is_plain_file_name(name)
}

/// Network mode declared in `[capabilities.network]`.
///
/// Defaults to [`NetworkMode::Deny`]. See `docs/plugins/README.md` for native vs
/// workerd semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NetworkMode {
    /// No outbound network (default). Jail and isolate both refuse guest
    /// fetches / coarse outbound.
    #[default]
    Deny,
    /// Coarse jail outbound (native) or workerd isolate egress.
    ///
    /// For **workerd**, pair with `domains` (isolate hostname allowlist;
    /// required and validated). For **native**, do **not** set `domains`;
    /// declare `tcp` for mediated `connect()`. Ambient internet sockets are
    /// not a grant (native-behind-workerd sibling jail is `NetPolicy::Deny`).
    Outbound,
}

/// One raw TCP grant: hostname or wildcard plus allowed destination ports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct TcpCapability {
    /// Hostname or `*.` prefix wildcard (IDNA-normalized at validate time).
    pub host: String,
    /// Destination ports that may be dialed. Empty is fail-closed (no ports).
    #[serde(default)]
    pub ports: Vec<u16>,
}

/// `[capabilities.network]` — mode plus optional workerd host allowlist.
///
/// Defaults to deny with an empty domain list. Unknown keys are rejected.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkCapabilities {
    /// Whether the guest may open outbound connections / isolate fetches.
    pub mode: NetworkMode,
    /// Workerd-only: initial-request host allowlist for isolate egress.
    ///
    /// Entries are exact hosts or `*.` prefix wildcards; validated with IDNA
    /// ToASCII at [`PluginManifest::validate`]. Must be empty for
    /// `runtime = "native"` and non-empty for workerd + outbound.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    /// Raw TCP (`connect`) grants. Fetch allowlists do not imply these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tcp: Vec<TcpCapability>,
    /// When true, fetch redirects may target undeclared **public** hosts.
    ///
    /// Address-space policy still applies: loopback / RFC1918 / link-local /
    /// metadata never piggy-back on this flag.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_undeclared_public_redirects: bool,
    /// Explicit CIDR grants beyond the public Internet (no blanket `private`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub address_cidrs: Vec<String>,
    /// Hosts that receive the plugin's own `User-Agent` instead of the host's.
    ///
    /// Every other request carries the host's honest agent
    /// ([`crate::host_user_agent`]). Declaring this table asks the operator
    /// for permission on the consent form, which shows the hosts and reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_user_agent: Option<OwnUserAgent>,
}

impl Default for NetworkCapabilities {
    fn default() -> Self {
        Self {
            mode: NetworkMode::Deny,
            domains: vec![],
            tcp: vec![],
            allow_undeclared_public_redirects: false,
            address_cidrs: vec![],
            own_user_agent: None,
        }
    }
}

/// Longest [`OwnUserAgent::reason`] a manifest may declare, in characters.
pub const MAX_OWN_USER_AGENT_REASON_CHARS: usize = 300;

/// Most hosts one [`OwnUserAgent`] table may list.
pub const MAX_OWN_USER_AGENT_HOSTS: usize = 32;

/// `[capabilities.network.own_user_agent]`: where a plugin keeps its own
/// `User-Agent`.
///
/// By default the host replaces every guest request's `User-Agent` with
/// `bookclerk/<version> (+https://bookclerk.app)`. A plugin that talks to a
/// store's app API, which answers only the store's own app, lists those hosts
/// here with a reason. The operator sees both on the consent form and may
/// refuse; refused or unlisted hosts get the host's agent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OwnUserAgent {
    /// Exact hosts or `*.` wildcards (never `*`), IDNA-normalized at
    /// validate time. Between 1 and [`MAX_OWN_USER_AGENT_HOSTS`] entries.
    pub hosts: Vec<String>,
    /// One sentence for the operator on why these hosts need the plugin's own
    /// agent, such as the app API contract it follows. Non-empty, at most
    /// [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters, no control characters.
    pub reason: String,
}

/// Maximum named database bindings one plugin may declare.
pub const MAX_DATABASE_BINDINGS: usize = 8;

/// Maximum length of one database binding name.
pub const MAX_DATABASE_BINDING_NAME_LEN: usize = 32;

/// True when `name` is a valid Workers-style binding name (`[A-Z][A-Z0-9_]*`).
#[must_use]
pub fn is_valid_database_binding_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_DATABASE_BINDING_NAME_LEN
        && name
            .chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_ascii_uppercase() || (i > 0 && c.is_ascii_digit()))
        && name.starts_with(|c: char| c.is_ascii_uppercase())
}

/// Most `[[buckets]]` rows a plugin may declare.
pub const MAX_BUCKET_BINDINGS: usize = 8;

/// Host bindings a plugin declared, resolved from the v3 manifest tables.
///
/// Derived view produced by [`PluginManifest::bindings`]; `[vars]`,
/// `[secrets]`, `[[kv_namespaces]]`, `[work_fs]`, `[oauth]`, and
/// `[[databases]]` each map onto one flag or list here so host code can gate
/// jail layout, consent, and env injection uniformly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BindingCapabilities {
    /// Guest may read plugin config delivered by the host (`[vars]`).
    pub config: bool,
    /// Guest may read sealed secrets / credentials via host bindings (`[secrets]`).
    pub secrets: bool,
    /// `[[kv_namespaces]]` is declared: the host grants one durable
    /// key/value namespace per row, served from the library database. This
    /// is a different capability from [`Self::databases`].
    pub plugin_kv: bool,
    /// Guest may use host-mediated work filesystem (`[work_fs]`).
    pub work_fs: bool,
    /// Guest signs in through the browser (`[oauth]`): the host serves the
    /// sign-in page on the library's origin and forwards each request to the
    /// guest's `loginRequest`.
    ///
    /// It grants no listener: the guest's jail network need is the same as
    /// without it (see [`PluginManifest::jail_network_need`]).
    pub oauth: bool,
    /// Guest may open host-brokered WebSockets (`[sockets]`): the
    /// `Sockets` binding plus the `SocketHandler` entrypoint that receives
    /// pushed messages while the process sleeps. Every target must also pass
    /// the `[capabilities.network]` grant.
    pub sockets: bool,
    /// Host serves inbound webhooks for the plugin (`[[webhooks]]`): the
    /// `WEBHOOKS` binding that pulls stored deliveries, plus the optional
    /// `webhookHandler` entrypoint the host wakes after storing one.
    pub webhooks: bool,
    /// Named plugin-owned database bindings (`[[databases]] binding = "DB"`).
    pub databases: Vec<String>,
    /// Named bucket bindings (`[[buckets]] binding = "FILES"`), in
    /// declaration order: each is a prefix of a storage destination the
    /// operator chooses on the consent form.
    pub buckets: Vec<String>,
    /// Named metrics dataset bindings (`[[metrics.datasets]] binding =
    /// "DOWNLOADS"`), in declaration order.
    pub metrics_datasets: Vec<String>,
    /// Host environment variables requested by `[capabilities.host_env]`,
    /// in declaration order.
    pub host_env: Vec<String>,
    /// Host file paths requested by `[capabilities.host_files]`, in
    /// declaration order.
    pub host_files: Vec<String>,
}

/// One `[[databases]]` row — an isolated plugin-owned database binding.
///
/// Each name binds a database provisioned by the active database adapter —
/// separate from the Bookclerk library and from every other plugin. Names
/// must be `[A-Z][A-Z0-9_]*`, unique, and at most
/// [`MAX_DATABASE_BINDING_NAME_LEN`] chars; the operator consents to each
/// binding before enable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DatabaseBindingManifest {
    /// Binding name exposed on `env` (Workers-style, e.g. `"DB"`).
    pub binding: String,
}

/// One `[[buckets]]` row — a bucket binding, shaped after Workers' R2
/// binding.
///
/// The guest sees `env.<binding>` with `put`, `get`, `head`, `list` and
/// `delete` over the keys under one prefix of one storage destination. The
/// manifest only names the binding: the operator picks the destination and
/// the prefix when approving `bucket:<binding>`, and every call goes
/// through the host's storage backend for that destination. Names must be
/// `[A-Z][A-Z0-9_]*` and unique among the plugin's bindings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BucketManifest {
    /// Binding name exposed on `env` (Workers-style, e.g. `"FILES"`).
    pub binding: String,
}

/// Most `[[metrics.datasets]]` rows a plugin may declare.
pub const MAX_METRICS_DATASETS: usize = 8;

/// Most blob names or doubles one `[[metrics.datasets]]` row declares:
/// a data point carries at most 20 of each (Workers Analytics Engine's
/// limit).
pub const MAX_DATASET_FIELDS: usize = 20;

/// Longest dataset, blob or double name, in bytes.
pub const MAX_DATASET_NAME_LEN: usize = 63;

/// Longest double unit, in bytes.
pub const MAX_DATASET_UNIT_LEN: usize = 31;

/// Metric name suffix the host gives every dataset's point counter
/// (`<dataset>.data_points`), so no double may take it.
pub const DATASET_POINTS_METRIC: &str = "data_points";

/// Custom metrics (`[metrics]`): dataset bindings a plugin writes data
/// points through.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MetricsManifest {
    /// `[[metrics.datasets]]` rows, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasets: Vec<MetricsDatasetManifest>,
}

impl MetricsManifest {
    /// Whether nothing is declared.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.datasets.is_empty()
    }
}

/// One `[[metrics.datasets]]` row: a binding with Workers Analytics
/// Engine's `writeDataPoint({ blobs, doubles, indexes })`, aggregated into
/// OTLP metrics.
///
/// Each double becomes a metric named `<dataset>.<name>`, with the blobs
/// as attributes named by `blobs`; a blob or double past the declared
/// names is called `blob<N>` or `double<N>` (counted from 1) and a double
/// past the declared ones is summed. The operator approves
/// `metrics:<binding>`, and the consent screen lists the blob names,
/// since their values leave the machine as attributes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MetricsDatasetManifest {
    /// Binding name exposed on `env` (Workers-style, e.g. `"DOWNLOADS"`).
    pub binding: String,
    /// Dataset name, the metric prefix: `[a-z][a-z0-9_]*`, at most
    /// [`MAX_DATASET_NAME_LEN`] bytes, unique in the plugin.
    pub dataset: String,
    /// Attribute names of `blob1` onwards, at most [`MAX_DATASET_FIELDS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blobs: Vec<String>,
    /// What `double1` onwards mean, at most [`MAX_DATASET_FIELDS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doubles: Vec<DatasetDoubleManifest>,
}

/// One `[[metrics.datasets.doubles]]` row: the meaning of one double.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DatasetDoubleManifest {
    /// Metric name suffix (`bytes` makes `<dataset>.bytes`):
    /// `[a-z][a-z0-9_]*`, at most [`MAX_DATASET_NAME_LEN`] bytes.
    pub name: String,
    /// How the values of one interval combine.
    #[serde(default)]
    pub aggregation: DatasetAggregation,
    /// UCUM unit (`By`, `s`, `{download}`), at most
    /// [`MAX_DATASET_UNIT_LEN`] printable ASCII bytes; empty for none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
}

/// How a dataset double's values combine into one metric.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DatasetAggregation {
    /// A running sum (an OTLP sum, not monotonic: values may be negative).
    #[default]
    Sum,
    /// A distribution (an OTLP histogram).
    Histogram,
    /// The latest value (an OTLP gauge).
    LastValue,
    /// The largest value of the interval (an OTLP gauge).
    Max,
}

/// Whether `name` is a dataset, blob or double name: `[a-z][a-z0-9_]*`,
/// at most [`MAX_DATASET_NAME_LEN`] bytes.
#[must_use]
pub fn is_valid_dataset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_DATASET_NAME_LEN
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// A named host binding (`[secrets]`, `[work_fs]`, `[oauth]`, `[[kv_namespaces]]`).
///
/// The `binding` key names the property on `env`; it defaults per table
/// (`SECRETS`, `WORK_FS`, `OAUTH`, `KV`) when omitted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct NamedBinding {
    /// Binding name exposed on `env`; empty means the table default.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub binding: String,
}

impl NamedBinding {
    /// Resolves the binding name, falling back to `default`.
    ///
    /// # Returns
    ///
    /// The author's `binding` when non-empty, else `default`.
    #[must_use]
    pub fn name_or<'a>(&'a self, default: &'a str) -> &'a str {
        if self.binding.is_empty() {
            default
        } else {
            &self.binding
        }
    }
}

/// One `[[kv_namespaces]]` row — a durable key/value namespace the host
/// serves from the library database, scoped to this plugin.
///
/// The `binding` key names the property on `env` (default `KV`). The
/// `namespace` defaults to the binding name lowercased, so two rows are
/// distinct stores unless they name the same namespace on purpose. Values
/// live in the library: an instance moved to another host reads its own keys.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct KvNamespaceManifest {
    /// Binding name exposed on `env`; empty means `KV`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub binding: String,
    /// Namespace the binding is scoped to (`[a-z0-9][a-z0-9._-]*`); empty
    /// means the binding name lowercased.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub namespace: String,
    /// Largest value in bytes (default [`DEFAULT_KV_MAX_VALUE_BYTES`], at
    /// most [`MAX_KV_VALUE_BYTES`]).
    #[serde(
        default = "default_kv_max_value_bytes",
        skip_serializing_if = "is_default_kv_max_value_bytes"
    )]
    pub max_value_bytes: u32,
    /// Most live keys in the namespace (default [`DEFAULT_KV_MAX_KEYS`], at
    /// most [`MAX_KV_KEYS`]); a `put` past the cap fails with `forbidden`.
    #[serde(
        default = "default_kv_max_keys",
        skip_serializing_if = "is_default_kv_max_keys"
    )]
    pub max_keys: u32,
}

impl Default for KvNamespaceManifest {
    fn default() -> Self {
        Self {
            binding: String::new(),
            namespace: String::new(),
            max_value_bytes: DEFAULT_KV_MAX_VALUE_BYTES,
            max_keys: DEFAULT_KV_MAX_KEYS,
        }
    }
}

impl KvNamespaceManifest {
    /// Resolves the binding name, falling back to `default`.
    #[must_use]
    pub fn name_or<'a>(&'a self, default: &'a str) -> &'a str {
        if self.binding.is_empty() {
            default
        } else {
            &self.binding
        }
    }

    /// Binding name on `env` (`KV` when omitted).
    #[must_use]
    pub fn binding_name(&self) -> &str {
        self.name_or(DEFAULT_KV_BINDING)
    }

    /// Namespace the binding is scoped to: the declared name, or the binding
    /// name lowercased.
    #[must_use]
    pub fn namespace_name(&self) -> String {
        if self.namespace.is_empty() {
            self.binding_name().to_ascii_lowercase()
        } else {
            self.namespace.clone()
        }
    }
}

/// Default `max_value_bytes` for `[[kv_namespaces]]`: 64 KiB.
pub const DEFAULT_KV_MAX_VALUE_BYTES: u32 = 65_536;
/// Largest `max_value_bytes` a namespace may declare: 1 MiB (the ABI cap).
pub const MAX_KV_VALUE_BYTES: u32 = 1_048_576;
/// Default `max_keys` for `[[kv_namespaces]]`.
pub const DEFAULT_KV_MAX_KEYS: u32 = 10_000;
/// Largest `max_keys` a namespace may declare.
pub const MAX_KV_KEYS: u32 = 1_000_000;

/// Serde default for `KvNamespaceManifest::max_value_bytes`.
fn default_kv_max_value_bytes() -> u32 {
    DEFAULT_KV_MAX_VALUE_BYTES
}

/// Serde default for `KvNamespaceManifest::max_keys`.
fn default_kv_max_keys() -> u32 {
    DEFAULT_KV_MAX_KEYS
}

/// Keeps `format_manifest` output minimal for the default value cap.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_default_kv_max_value_bytes(value: &u32) -> bool {
    *value == DEFAULT_KV_MAX_VALUE_BYTES
}

/// Keeps `format_manifest` output minimal for the default key cap.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_default_kv_max_keys(value: &u32) -> bool {
    *value == DEFAULT_KV_MAX_KEYS
}

/// Default `binding` for `[secrets]`.
pub const DEFAULT_SECRETS_BINDING: &str = "SECRETS";
/// Default `binding` for `[work_fs]`.
pub const DEFAULT_WORK_FS_BINDING: &str = "WORK_FS";
/// Default `binding` for `[oauth]`.
pub const DEFAULT_OAUTH_BINDING: &str = "OAUTH";
/// Default `binding` for `[sockets]`.
pub const DEFAULT_SOCKETS_BINDING: &str = "SOCKETS";

/// The `NOTIFY` binding a plugin with `[[notifications.types]]`, or a
/// notifier with `delivery_reports`, receives;
/// its name is fixed, so no other binding may take it.
pub const NOTIFY_BINDING: &str = "NOTIFY";

/// The `AI` binding a plugin with `[ai].calls` receives; its name is
/// fixed, so no other binding may take it.
pub const AI_BINDING: &str = "AI";

/// `env` name of the `[bindings.library]` binding.
pub const LIBRARY_BINDING: &str = "LIBRARY";

/// `env` name of the `[bindings.discover]` binding.
pub const DISCOVER_BINDING: &str = "DISCOVER";

/// The `ACTIVITY` binding a plugin with `[bindings.activity.*]` receives;
/// its name is fixed, so no other binding may take it.
pub const ACTIVITY_BINDING: &str = "ACTIVITY";

/// The `PATRONS` binding a plugin with `[bindings.patrons]` receives; its
/// name is fixed, so no other binding may take it.
pub const PATRONS_BINDING: &str = "PATRONS";

/// Default `binding` for `[[kv_namespaces]]`.
pub const DEFAULT_KV_BINDING: &str = "KV";
/// Default `binding` for `[[events.producers]]`.
pub const DEFAULT_EVENTS_BINDING: &str = "EVENTS";
/// Binding name the host uses for operator config (`[vars]`).
pub const CONFIG_BINDING: &str = "CONFIG";
/// Binding name the host uses for the network grant (`env.NETWORK`); no
/// declared binding may take it.
pub const NETWORK_BINDING: &str = "NETWORK";

/// Most `[triggers] crons` entries one manifest may declare.
pub const MAX_CRON_TRIGGERS: usize = 8;

/// `[triggers]` — handlers on the default entrypoint the host invokes.
///
/// Mirrors `wrangler.jsonc` `triggers`: `crons` are Workers-style
/// `scheduled(controller)` triggers, and `jobs` are durable commands
/// (`job(controller)`). Event triggers live under `[[events.consumers]]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct TriggersManifest {
    /// Five-field UTC cron schedules the default entrypoint's
    /// `scheduled(controller)` handles (`*/30 * * * *`). At most
    /// [`MAX_CRON_TRIGGERS`], no duplicates. Empty means no cron trigger.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crons: Vec<crate::cron::CronSchedule>,
    /// Command types the default entrypoint's `job(controller)` handles
    /// (snake_case, e.g. `stream_copy`). Empty means no job trigger.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<String>,
}

impl TriggersManifest {
    /// True when no trigger is declared (omit `[triggers]`).
    fn is_default(&self) -> bool {
        self.jobs.is_empty() && self.crons.is_empty()
    }
}

/// Full `[capabilities]` table required on every manifest.
///
/// Only `network` remains here in v3 (consent has no Wrangler analogue);
/// bindings and triggers moved to top-level Wrangler-shaped tables.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesManifest {
    /// Network mode and optional workerd domain allowlist.
    pub network: NetworkCapabilities,
    /// Host environment variables the plugin asks to read
    /// (`[capabilities.host_env]`), delivered as [`HOST_ENV_BINDING`] once
    /// the operator approves them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_env: Option<HostEnvCapability>,
    /// Host files or folders the plugin asks to read
    /// (`[capabilities.host_files]`), delivered as [`HOST_FILES_BINDING`]
    /// once the operator approves them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_files: Option<HostFilesCapability>,
    /// Further hosts the plugin's cover, picture and sample addresses may
    /// name (`[capabilities.media_hosts]`), once the operator approves them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_hosts: Option<MediaHostsCapability>,
    /// A graphics card for the plugin's own computing
    /// (`[capabilities.gpu]`), where the node has one and the grant allows
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuCapability>,
}

/// Most hosts one [`MediaHostsCapability`] may list.
pub const MAX_MEDIA_HOSTS: usize = 32;

/// Binding name of the approved host environment variables on `env`.
pub const HOST_ENV_BINDING: &str = "HOST_ENV";

/// Binding name of the approved host files on `env`.
pub const HOST_FILES_BINDING: &str = "HOST_FILES";

/// Most variables one [`HostEnvCapability`] may list.
pub const MAX_HOST_ENV_NAMES: usize = 32;

/// Longest variable name a [`HostEnvCapability`] may list, in bytes.
pub const MAX_HOST_ENV_NAME_LEN: usize = 64;

/// Most paths one [`HostFilesCapability`] may list.
pub const MAX_HOST_FILE_PATHS: usize = 8;

/// Longest path a [`HostFilesCapability`] may list, in bytes.
pub const MAX_HOST_FILE_PATH_LEN: usize = 200;

/// Variable-name prefix a plugin may never ask for: the host's own settings
/// and secrets (operator token, `master.key` password) live under it.
pub const RESERVED_HOST_ENV_PREFIX: &str = "BOOKCLERK_";

/// Prefix of every host environment variable a plugin can be given:
/// `BOOKCLERK_PLUGIN_<ID>__<NAME>`, see [`host_env_variable`].
pub const HOST_ENV_PLUGIN_PREFIX: &str = "BOOKCLERK_PLUGIN_";

/// The host environment variable that carries `name` for plugin `plugin_id`:
/// `BOOKCLERK_PLUGIN_<ID>__<NAME>`, with the id upper-cased.
///
/// Two underscores separate the id from the name. An id never holds two in a
/// row and never ends in one, so no two plugins share a variable, whatever
/// names they list.
///
/// # Arguments
///
/// * `plugin_id` - The manifest `id` (`[a-z0-9_]{2,32}`).
/// * `name` - A [`HostEnvCapability::names`] entry.
///
/// # Returns
///
/// The variable the operator sets, such as
/// `BOOKCLERK_PLUGIN_S3__AWS_ACCESS_KEY_ID`.
#[must_use]
pub fn host_env_variable(plugin_id: &str, name: &str) -> String {
    format!(
        "{HOST_ENV_PLUGIN_PREFIX}{}__{name}",
        plugin_id.to_ascii_uppercase()
    )
}

/// `[capabilities.host_env]`: values the operator sets in the host's
/// environment for this plugin, such as the AWS SDK's `AWS_ACCESS_KEY_ID`.
///
/// The host reads only its own prefix: name `N` of plugin `id` comes from
/// `BOOKCLERK_PLUGIN_<ID>__N` ([`host_env_variable`]), never from `N` itself,
/// so nothing outside that prefix reaches a plugin. The consent form shows
/// every name, the variable it comes from and the reason; the operator
/// approves or clears each one. Approved variables that are set reach the
/// guest under the short name as the read-only [`HOST_ENV_BINDING`] binding
/// (never as process environment), and their values are registered for log
/// redaction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostEnvCapability {
    /// Exact variable names, `[A-Z_][A-Z0-9_]*`, between 1 and
    /// [`MAX_HOST_ENV_NAMES`] unique entries of at most
    /// [`MAX_HOST_ENV_NAME_LEN`] bytes, none under
    /// [`RESERVED_HOST_ENV_PREFIX`].
    pub names: Vec<String>,
    /// One sentence for the operator on what the plugin reads them for.
    /// Non-empty, at most [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters, no
    /// control characters.
    pub reason: String,
}

/// `[capabilities.host_files]`: files or folders on the host that a plugin
/// asks to read, such as `~/.aws` or `xdg-config/rclone`.
///
/// The consent form shows every path and the reason; the operator approves
/// or clears each one. The host reads approved paths itself when it opens
/// the guest and hands the contents over as the read-only
/// [`HOST_FILES_BINDING`] binding; the guest never gets a file handle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostFilesCapability {
    /// Paths in one of the [`crate::HostPath`] forms, none inside a
    /// protected folder; between 1 and [`MAX_HOST_FILE_PATHS`] unique
    /// entries of at most [`MAX_HOST_FILE_PATH_LEN`] bytes. A folder
    /// grants the regular files directly inside it, not its subfolders.
    pub paths: Vec<String>,
    /// One sentence for the operator on what the plugin reads them for.
    /// Non-empty, at most [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters, no
    /// control characters.
    pub reason: String,
}

/// `[capabilities.gpu]`: the plugin may compute on the node's graphics
/// card.
///
/// Only a `runtime = "native"` plugin may ask. The capability is always
/// optional: a node may have no card, its operator may have turned graphics
/// cards off, or the grant may be refused, and the plugin must then work on
/// the processor. The plugin never names a device; the host finds the
/// card's device files itself and adds them to the jail.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GpuCapability {
    /// One sentence for the operator on what the plugin computes on the
    /// card. Non-empty, at most [`MAX_OWN_USER_AGENT_REASON_CHARS`]
    /// characters, no control characters.
    pub reason: String,
}

/// `[capabilities.media_hosts]`: hosts beyond the plugin's own network grant
/// that serve the covers, pictures and samples its replies name.
///
/// The plugin itself never reaches these hosts. The host drops an address
/// that neither the network grant nor an approved entry here covers
/// ([`crate::MediaAddresses`]), and the consent form shows every entry and
/// the reason; the operator approves or clears each one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MediaHostsCapability {
    /// Exact hosts or `*.` wildcards (never `*`), between 1 and
    /// [`MAX_MEDIA_HOSTS`] unique entries.
    pub hosts: Vec<String>,
    /// One sentence for the operator on what the hosts serve. Non-empty, at
    /// most [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters, no control
    /// characters.
    pub reason: String,
}

/// True when `name` is a variable name a plugin may ask to read: the
/// `[A-Z_][A-Z0-9_]*` grammar, at most [`MAX_HOST_ENV_NAME_LEN`] bytes, and
/// not under [`RESERVED_HOST_ENV_PREFIX`].
#[must_use]
pub fn is_valid_host_env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_HOST_ENV_NAME_LEN
        && name.starts_with(|c: char| c == '_' || c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c == '_' || c.is_ascii_uppercase() || c.is_ascii_digit())
        && !name.starts_with(RESERVED_HOST_ENV_PREFIX)
}

/// True when `path` is a host file path a plugin may ask to read: one of
/// the [`crate::HostPath`] forms (`~/<path>`, an `xdg-*` folder, `/<path>`
/// or `C:/<path>`), at most [`MAX_HOST_FILE_PATH_LEN`] bytes, and not
/// naming a protected folder ([`crate::HostPath::is_protected`]).
#[must_use]
pub fn is_valid_host_file_path(path: &str) -> bool {
    path.len() <= MAX_HOST_FILE_PATH_LEN
        && crate::HostPath::parse(path).is_some_and(|parsed| !parsed.is_protected())
}

/// One `[[events.consumers]]` row — a durable domain-event trigger for the
/// default entrypoint's `event(batch)` handler.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EventConsumer {
    /// Versioned event type (`book_acquired`, …).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Schema versions this guest can consume (default `[1]`).
    #[serde(default = "default_schema_versions")]
    pub schema_versions: Vec<u32>,
    /// Whether `EventResult::Suspended` is supported for this type.
    #[serde(default)]
    pub supports_suspend: bool,
    /// Concurrency class copied onto deliveries (default `"network"`).
    #[serde(default = "default_resource_class")]
    pub resource_class: String,
    /// Optional host-owned payload object filter (top-level key equality).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<serde_json::Value>,
    /// Redelivery attempts before dead-lettering; `None` uses the host default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u32>,
    /// Seconds a delivery may wait, due but never handed to the plugin, before
    /// the host expires it (Cloudflare Queues' message retention period).
    /// `None` uses the host default; the value is
    /// [`MIN_MESSAGE_RETENTION_SECS`]`..=`[`MAX_MESSAGE_RETENTION_SECS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_retention_period: Option<u32>,
    /// Whether the plugin cannot be enabled when an Administrator refuses
    /// the event's scope. Needs a [`Self::reason`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Whether the plugin asks to learn who the event is about: the patron,
    /// the store account or the holder. Without it the host leaves those
    /// fields out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<crate::IdentityRequest>,
    /// Why the plugin wants the event, shown on the consent screen: one line
    /// of at most [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Plugin keys (`platform:bookclerk/source-chirp`) to accept the event
    /// from; empty accepts any publisher. Only for events plugins publish.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
}

impl Eq for EventConsumer {}

/// One `[[events.producers]]` row — an event type the plugin may publish
/// through its `EVENTS` binding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EventProducer {
    /// Event type the plugin publishes (snake_case).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Publisher binding name on `env` (default `EVENTS`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub binding: String,
    /// Whether the plugin cannot be enabled when an Administrator refuses to
    /// let it publish the event. Needs a [`Self::reason`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Why the plugin publishes the event, shown on the consent screen: one
    /// line of at most [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl EventProducer {
    /// Resolves the publisher binding name (default [`DEFAULT_EVENTS_BINDING`]).
    #[must_use]
    pub fn binding_name(&self) -> &str {
        if self.binding.is_empty() {
            DEFAULT_EVENTS_BINDING
        } else {
            &self.binding
        }
    }
}

/// Default `[1]` when a consumer omits `schema_versions`.
fn default_schema_versions() -> Vec<u32> {
    vec![1]
}

/// Default `"network"` when a consumer omits `resource_class`.
fn default_resource_class() -> String {
    "network".into()
}

/// `[events]` — consumers (triggers) and producers (publish grants).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct EventsManifest {
    /// Event types delivered to the default entrypoint's `event(batch)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers: Vec<EventConsumer>,
    /// Event types the plugin may publish.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub producers: Vec<EventProducer>,
}

impl EventsManifest {
    /// True when neither consumers nor producers are declared (omit `[events]`).
    fn is_default(&self) -> bool {
        self.consumers.is_empty() && self.producers.is_empty()
    }
}

/// Domain event types only the host emits.
///
/// Each type is one fact:
///
/// - `book_queued`, `book_download_started`, `book_acquired`,
///   `book_acquire_failed` and `book_acquire_reset` follow an edition's
///   acquire state, each written with it. `book_acquired` is written by the
///   host once a source plugin's acquire handler returns, or when an upload
///   is stored; the source never publishes it.
/// - `edition_linked`, `edition_updated` and `holding_added` are written by
///   the library model resolver in the same batch as the listing they
///   describe, `holding_removed` in the batch that deletes the holding (a
///   scan no longer lists it, or its account was revoked or remapped), and
///   `holding_access_ended` and `holding_access_restored` when a store ends
///   or renews a holder's access to a listing it still holds.
/// - `ingest_batch_finished` is written when an upload or storage intake
///   batch reaches a final state.
/// - `wishlist_added`, `wishlist_updated`, `wishlist_removed`,
///   `follow_added`, `follow_updated` and `follow_removed` report a
///   patron's wishlist and the series and people they follow.
/// - `progress_started`, `progress_updated` and `progress_finished` report
///   how far a patron got in an edition or that they finished a work, and
///   `progress_synced` that a listening sync changed what someone has
///   started or finished.
/// - `reading_status_changed`, `rating_saved`, `rating_removed`,
///   `review_saved` and `review_removed` report a patron's shelf, ratings
///   and review of a work.
///
/// Plugins consume these types but cannot declare them under
/// `[[events.producers]]`.
pub const HOST_EVENT_TYPES: [&str; 27] = [
    "book_queued",
    "book_download_started",
    "book_acquired",
    "book_acquire_failed",
    "book_acquire_reset",
    "edition_linked",
    "edition_updated",
    "holding_added",
    "holding_removed",
    "holding_access_ended",
    "holding_access_restored",
    "ingest_batch_finished",
    "wishlist_added",
    "wishlist_updated",
    "wishlist_removed",
    "follow_added",
    "follow_updated",
    "follow_removed",
    "progress_started",
    "progress_updated",
    "progress_finished",
    "progress_synced",
    "reading_status_changed",
    "rating_saved",
    "rating_removed",
    "review_saved",
    "review_removed",
];

/// True when `event_type` is in [`HOST_EVENT_TYPES`].
#[must_use]
pub fn is_host_event_type(event_type: &str) -> bool {
    HOST_EVENT_TYPES.contains(&event_type)
}

/// Maximum length of a queue name.
pub const MAX_QUEUE_NAME_LEN: usize = 63;
/// Queue-name prefixes only the host may use (`core.events`, `node.<id>`).
pub const RESERVED_QUEUE_PREFIXES: [&str; 2] = ["core.", "node."];
/// Default `max_batch_size` for `[[queues.consumers]]`.
pub const DEFAULT_QUEUE_MAX_BATCH_SIZE: u32 = 10;
/// Largest `max_batch_size` a consumer may declare.
pub const MAX_QUEUE_BATCH_SIZE: u32 = 100;
/// Default `max_batch_timeout` (seconds) for `[[queues.consumers]]`.
pub const DEFAULT_QUEUE_MAX_BATCH_TIMEOUT_SECS: u32 = 5;
/// Largest `max_batch_timeout` (seconds) a consumer may declare.
pub const MAX_QUEUE_BATCH_TIMEOUT_SECS: u32 = 60;
/// Default `max_retries` for `[[queues.consumers]]`.
pub const DEFAULT_QUEUE_MAX_RETRIES: u32 = 3;
/// Largest `max_retries` a consumer may declare.
pub const MAX_QUEUE_RETRIES: u32 = 100;
/// Largest `retry_delay` (seconds) a consumer may declare: 12 hours.
pub const MAX_QUEUE_RETRY_DELAY_SECS: u32 = 43_200;
/// Smallest `message_retention_period` (seconds) an event or queue consumer
/// may declare: one minute, as in Cloudflare Queues.
pub const MIN_MESSAGE_RETENTION_SECS: u32 = 60;
/// Largest `message_retention_period` (seconds) an event or queue consumer
/// may declare: 14 days, as in Cloudflare Queues. The host also caps it at
/// `events.retention_days`.
pub const MAX_MESSAGE_RETENTION_SECS: u32 = 1_209_600;

/// True when `name` is a valid queue name: `[a-z0-9][a-z0-9._-]*`, at most
/// [`MAX_QUEUE_NAME_LEN`] characters.
#[must_use]
pub fn is_valid_queue_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_QUEUE_NAME_LEN
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// Checks a consumer's optional `message_retention_period`.
///
/// # Arguments
///
/// * `field` - The consumer row, such as `events.consumers[0]`, for the error.
/// * `secs` - The declared retention in seconds; `None` passes.
///
/// # Errors
///
/// Returns an error naming `field` when `secs` is outside
/// [`MIN_MESSAGE_RETENTION_SECS`]`..=`[`MAX_MESSAGE_RETENTION_SECS`].
fn validate_message_retention(field: &str, secs: Option<u32>) -> Result<()> {
    match secs {
        Some(secs)
            if !(MIN_MESSAGE_RETENTION_SECS..=MAX_MESSAGE_RETENTION_SECS).contains(&secs) =>
        {
            Err(Error::message(format!(
                "plugin.toml: {field}.message_retention_period must be \
                 {MIN_MESSAGE_RETENTION_SECS}..={MAX_MESSAGE_RETENTION_SECS} seconds"
            )))
        }
        _ => Ok(()),
    }
}

/// True when `name` starts with a [`RESERVED_QUEUE_PREFIXES`] entry.
#[must_use]
pub fn is_reserved_queue_name(name: &str) -> bool {
    RESERVED_QUEUE_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// `[queues]` — Workers Queues producers (send bindings) and consumers
/// (`queue(batch)` triggers).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct QueuesManifest {
    /// Queues the plugin may send to, one `env.<BINDING>` each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub producers: Vec<QueueProducer>,
    /// Queues delivered to the default entrypoint's `queue(batch)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers: Vec<QueueConsumer>,
}

impl QueuesManifest {
    /// True when neither producers nor consumers are declared (omit `[queues]`).
    fn is_default(&self) -> bool {
        self.producers.is_empty() && self.consumers.is_empty()
    }
}

/// One `[[queues.producers]]` row — a queue the plugin may send to through
/// the named `env` binding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QueueProducer {
    /// Queue name (`[a-z0-9][a-z0-9._-]*`; `core.` and `node.` are reserved).
    pub queue: String,
    /// Binding name on `env` (`[A-Z][A-Z0-9_]*`); required, as in Wrangler.
    pub binding: String,
}

/// One `[[queues.consumers]]` row — a durable queue trigger for the default
/// entrypoint's `queue(batch)` handler.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QueueConsumer {
    /// Queue name to consume.
    pub queue: String,
    /// Most messages in one `queue(batch)` call (default
    /// [`DEFAULT_QUEUE_MAX_BATCH_SIZE`], at most [`MAX_QUEUE_BATCH_SIZE`]).
    #[serde(default = "default_queue_max_batch_size")]
    pub max_batch_size: u32,
    /// Longest wait, in seconds, to fill a batch (default
    /// [`DEFAULT_QUEUE_MAX_BATCH_TIMEOUT_SECS`]).
    #[serde(default = "default_queue_max_batch_timeout")]
    pub max_batch_timeout: u32,
    /// Redeliveries before a message is dead-lettered (default
    /// [`DEFAULT_QUEUE_MAX_RETRIES`]).
    #[serde(default = "default_queue_max_retries")]
    pub max_retries: u32,
    /// Queue that receives messages after `max_retries` is exhausted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_letter_queue: Option<String>,
    /// Seconds a retried message waits before redelivery (default `0`).
    #[serde(default)]
    pub retry_delay: u32,
    /// Most concurrent `queue(batch)` invocations across the library; `None`
    /// lets the host choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<u32>,
    /// Seconds a message may wait, due but never handed to the plugin, before
    /// the host expires it. `None` uses the host default; the value is
    /// [`MIN_MESSAGE_RETENTION_SECS`]`..=`[`MAX_MESSAGE_RETENTION_SECS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_retention_period: Option<u32>,
}

/// Serde default for [`QueueConsumer::max_batch_size`].
fn default_queue_max_batch_size() -> u32 {
    DEFAULT_QUEUE_MAX_BATCH_SIZE
}

/// Serde default for [`QueueConsumer::max_batch_timeout`].
fn default_queue_max_batch_timeout() -> u32 {
    DEFAULT_QUEUE_MAX_BATCH_TIMEOUT_SECS
}

/// Serde default for [`QueueConsumer::max_retries`].
fn default_queue_max_retries() -> u32 {
    DEFAULT_QUEUE_MAX_RETRIES
}

/// Serde skip predicate for the optional `[vars]` table.
fn vars_is_none(v: &Option<std::collections::BTreeMap<String, toml::Value>>) -> bool {
    v.is_none()
}

/// `[workerd]` — WorkerCode-equivalent isolate configuration.
///
/// Required when [`PluginRuntimeKind::Workerd`]. Maps closely to Cloudflare
/// Worker module config consumed by `bookclerk-workerd`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkerdRuntimeManifest {
    /// Cloudflare compatibility date (`YYYY-MM-DD`). A date newer than the pin
    /// ([`crate::WORKERD_PIN_COMPAT_DATE`]) warns and loads at that pin.
    pub compatibility_date: String,
    /// Author compatibility flags. Only the Python pair is allowed, and only
    /// when the guest has a Python module. See
    /// [`crate::PYTHON_COMPATIBILITY_FLAGS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compatibility_flags: Vec<String>,
    /// Entrypoint module filename relative to the modules tree (e.g. `index.js`).
    pub main_module: String,
    /// Directory containing worker modules (default `"modules"`).
    #[serde(default = "default_modules_dir")]
    pub modules_dir: String,
    /// Named export used as the Worker entrypoint (default `"default"`).
    #[serde(default = "default_entrypoint")]
    pub entrypoint: String,
    /// Optional CPU / subrequest budgets (host-clamped; see [`WorkerdLimits`]).
    #[serde(default, skip_serializing_if = "WorkerdLimits::is_default")]
    pub limits: WorkerdLimits,
}

/// Default worker modules directory (`modules`) when `[workerd]` omits it.
fn default_modules_dir() -> String {
    "modules".into()
}

/// Default named export (`default`) used as the Worker entrypoint.
fn default_entrypoint() -> String {
    "default".into()
}

/// Optional workerd resource limits under `[workerd.limits]`.
///
/// Local workerd does **not** Cap'n Proto-emit `cpuMs` / `subRequests`. Bookclerk
/// clamps these values, injects `subrequests` into egress policy JSON via
/// [`crate::EgressPolicy::from_manifest`], and maps `cpu_ms` onto jail Spec CPU
/// rate (plus memory/process ceilings) for OS enforcement.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerdLimits {
    /// Soft CPU budget in milliseconds (unset/`0` → [`Self::DEFAULT_CPU_MS`],
    /// then clamped to [`Self::MAX_CPU_MS`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u32>,
    /// Soft outbound fetch budget (unset/`0` → [`Self::DEFAULT_SUBREQUESTS`],
    /// then clamped to [`Self::MAX_SUBREQUESTS`]). Injected into
    /// `EGRESS_POLICY.subrequests` for workerd guests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subrequests: Option<u32>,
}

/// Concrete limits after applying host defaults and hard caps.
///
/// Produced by [`WorkerdLimits::effective`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveWorkerdLimits {
    /// Effective CPU budget in milliseconds.
    pub cpu_ms: u32,
    /// Effective outbound fetch / subrequest budget.
    pub subrequests: u32,
}

impl WorkerdLimits {
    /// Default CPU budget when unset or `0` (matches Echo examples): 30_000 ms.
    pub const DEFAULT_CPU_MS: u32 = 30_000;
    /// Default outbound fetch budget when unset or `0` (matches Echo examples): 50.
    pub const DEFAULT_SUBREQUESTS: u32 = 50;
    /// Hard host cap for CPU budget (ms): 120_000.
    pub const MAX_CPU_MS: u32 = 120_000;
    /// Hard host cap for outbound fetch budget: 1_000.
    pub const MAX_SUBREQUESTS: u32 = 1_000;

    /// True when both limit fields are unset (omit `[workerd.limits]`).
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Resolves concrete limits: unset/`0` → defaults, then clamp to hard caps.
    ///
    /// # Returns
    ///
    /// [`EffectiveWorkerdLimits`] with `cpu_ms` and `subrequests` in range
    /// `[default, max]` (or exactly the author value when already in range).
    #[must_use]
    pub fn effective(&self) -> EffectiveWorkerdLimits {
        EffectiveWorkerdLimits {
            cpu_ms: clamp_limit(self.cpu_ms, Self::DEFAULT_CPU_MS, Self::MAX_CPU_MS),
            subrequests: clamp_limit(
                self.subrequests,
                Self::DEFAULT_SUBREQUESTS,
                Self::MAX_SUBREQUESTS,
            ),
        }
    }

    /// Alias for [`Self::effective`].
    #[must_use]
    pub fn clamp(&self) -> EffectiveWorkerdLimits {
        self.effective()
    }
}

/// Treats unset/`0` as `default`, then caps at the host hard maximum.
fn clamp_limit(raw: Option<u32>, default: u32, max: u32) -> u32 {
    match raw {
        None | Some(0) => default,
        Some(n) => n.min(max),
    }
}

/// One module entry in `[[modules]]` (workerd script packages).
///
/// Used for packaging, Python detection ([`crate::manifest_needs_python`]),
/// and documenting the isolate module graph alongside `[workerd].main_module`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModuleSpec {
    /// Module name as known to the isolate (often matches the filename).
    pub name: String,
    /// Path relative to the plugin package root (or modules dir).
    ///
    /// When omitted or empty, [`Self::name`] is the source file in the modules
    /// directory. An explicit path is the only load-set key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// Module type string (TOML key `type`; default `"js"`). Use `"python"`
    /// for Pyodide modules.
    #[serde(default = "default_module_type")]
    #[serde(rename = "type")]
    pub module_type: String,
}

/// Default `[[modules]]` type (`js`) when the TOML `type` key is omitted.
fn default_module_type() -> String {
    "js".into()
}

/// On-disk plugin descriptor (`plugin.toml`, `api_version = 3`).
///
/// Root table for install / discovery, shaped after `wrangler.jsonc`: the
/// plugin exports named [`Entrypoint`]s, declares triggers for its default
/// entrypoint (`[triggers]`, `[[events.consumers]]`), and lists the host
/// bindings it expects on `env` (`[vars]`, `[secrets]`, `[[kv_namespaces]]`,
/// `[work_fs]`, `[oauth]`, `[[databases]]`, `[[events.producers]]`). Parse
/// with [`Self::parse`] (deserialize + [`Self::validate`]). Unknown keys are
/// rejected.
///
/// # Validation highlights
///
/// - `api_version` must equal [`bookclerk_plugin_abi::PRODUCT_API_VERSION`]
/// - `id` must pass [`crate::validate_plugin_id`]
/// - at least one entrypoint or trigger must be declared
/// - native requires `command`; workerd requires `[workerd]` with date + main
/// - `domains` forbidden on native (use `tcp` for mediated sockets); required for workerd + outbound
/// - optional `logo` must pass [`crate::validate_logo`]
/// - optional `description` must pass [`crate::validate_description`]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// ABI / schema version. Must equal [`bookclerk_plugin_abi::PRODUCT_API_VERSION`].
    pub api_version: u32,
    /// Display / CLI alias (`[a-z0-9_]{2,32}` grammar). Not a privilege.
    pub id: String,
    /// Optional human-readable display name for Settings / Accounts UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// One plain sentence saying what the plugin is for, shown under its name
    /// in Settings. Validated by [`crate::validate_description`] when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Package version. Required for enrollment and `bookclerk plugin check`
    /// and must be semver: the host pins the `[[settings]]` schema with it
    /// (see [`Self::package_version`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Settings / UI logo: `https://…` URL or relative image path under the
    /// plugin root. Validated by [`crate::validate_logo`] when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    /// Guest runtime (`native` default, or `workerd`). Selects the backend
    /// behind `bookclerk-workerd`; it does not change the ABI.
    #[serde(default)]
    pub runtime: PluginRuntimeKind,
    /// Native executable path relative to the install root (required when
    /// `runtime = "native"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<PathBuf>,
    /// Extra argv passed after `command` for native guests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Named entrypoints this plugin exports (`["storefront", "cli"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrypoints: Vec<Entrypoint>,
    /// Workerd isolate config (required when `runtime = "workerd"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workerd: Option<WorkerdRuntimeManifest>,
    /// Optional module list for workerd packages (`[[modules]]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<ModuleSpec>,
    /// Default-entrypoint triggers other than events (`[triggers]`).
    #[serde(default, skip_serializing_if = "TriggersManifest::is_default")]
    pub triggers: TriggersManifest,
    /// Event consumers (triggers) and producers (publish grants).
    #[serde(default, skip_serializing_if = "EventsManifest::is_default")]
    pub events: EventsManifest,
    /// What the plugin looks up and changes for patrons (`[bindings]`).
    #[serde(default, skip_serializing_if = "crate::BindingsManifest::is_default")]
    pub bindings: crate::BindingsManifest,
    /// Isolated plugin-owned database bindings (`[[databases]]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub databases: Vec<DatabaseBindingManifest>,
    /// Operator config binding (`[vars]`). Declares that the guest receives
    /// `CONFIG`; an empty table is the usual form. Values come from
    /// `[[settings]]` defaults and the plugin instance document.
    #[serde(default, skip_serializing_if = "vars_is_none")]
    pub vars: Option<std::collections::BTreeMap<String, toml::Value>>,
    /// Operator settings schema (`[[settings]]`): the keys an instance
    /// document may set, their types, enum values, and defaults. Non-secret
    /// entries need `[vars]`; `type = "secret"` entries need `[secrets]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<SettingSpec>,
    /// Sealed secrets binding (`[secrets]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<NamedBinding>,
    /// Per-plugin key/value storage bindings (`[[kv_namespaces]]`).
    ///
    /// Durable `env.<BINDING>` (default `KV`) served from the library
    /// database, distinct from [`Self::databases`]: a Workers `KVNamespace`
    /// surface (`get` / `put` / `delete` / `list`, expiration, metadata) that
    /// follows the instance across hosts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kv_namespaces: Vec<KvNamespaceManifest>,
    /// Bucket bindings (`[[buckets]]`): `env.<BINDING>` reads and writes
    /// the objects under one prefix of a storage destination the operator
    /// chooses, the way a Worker uses an R2 bucket.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<BucketManifest>,
    /// Workers Queues (`[queues]` with `[[queues.producers]]` /
    /// `[[queues.consumers]]`): send bindings and `queue(batch)` triggers on
    /// the host outbox. The domain-event bus (`[events]`) is the host's own
    /// `core.events` queue; `[queues]` names plugin-owned queues.
    #[serde(default, skip_serializing_if = "QueuesManifest::is_default")]
    pub queues: QueuesManifest,
    /// Codes made in the web app that link an account elsewhere to a patron
    /// or connect something for the whole library (`[link_codes]`); see
    /// [`crate::LinkCodesManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_codes: Option<crate::LinkCodesManifest>,
    /// Work filesystem binding (`[work_fs]`), for native plugins only.
    ///
    /// Says the guest keeps files in its jail's own folders; the host hands
    /// out no store for it, so a workerd plugin that declares it is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_fs: Option<NamedBinding>,
    /// Browser sign-in binding (`[oauth]`): the host serves the sign-in and
    /// forwards it to the guest's `loginRequest`; it grants no listener.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<NamedBinding>,
    /// Host-brokered WebSocket binding (`[sockets]`, default `SOCKETS`).
    ///
    /// The host holds each socket the guest opens, answers declared
    /// heartbeats itself, and wakes the guest's `SocketHandler` only when a
    /// real message arrives, so the guest process may sleep in between. Needs
    /// `[capabilities.network] mode = "outbound"`; every URL must also pass
    /// the network grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sockets: Option<NamedBinding>,
    /// Inbound webhooks the host serves for each instance (`[[webhooks]]`);
    /// see [`crate::webhooks`]. Declaring any grants the fixed
    /// [`crate::WEBHOOKS_BINDING`] binding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<crate::WebhookManifest>,
    /// How the store accounts this storefront connects may be shared
    /// between Bookclerk instances (`credentials`); see
    /// [`CredentialSharing`] and [`Self::credential_sharing`]. Only a
    /// plugin with the `storefront` entrypoint may set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials: Option<CredentialSharing>,
    /// Media the plugin works with (`[media]`): required for plugins that
    /// export the `storefront` or `metadata` entrypoint and forbidden for
    /// every other plugin. `describe()` must return the same lists; see
    /// [`MediaManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaManifest>,
    /// Sources whose own ids the plugin reports (`[source_ids]`): optional,
    /// for plugins that export the `storefront`, `metadata` or
    /// `metadataFiles` entrypoint; see [`SourceIdsManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ids: Option<SourceIdsManifest>,
    /// How fast the host may download from one store account (`[acquire]`):
    /// optional, storefronts only; see [`AcquireManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acquire: Option<AcquireManifest>,
    /// Outside services an account's owner may be asked to allow
    /// (`[[account_permissions]]`): optional, storefronts only; see
    /// [`crate::account_permissions`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub account_permissions: Vec<crate::AccountPermissionManifest>,
    /// Metadata file dialects (`[metadata_files]`): required for plugins
    /// that export the `metadataFiles` entrypoint and forbidden for every
    /// other plugin; see [`MetadataFilesManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_files: Option<MetadataFilesManifest>,
    /// How a metadata provider's calls reach its service (`[metadata]`):
    /// optional, metadata providers only; see [`MetadataManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<MetadataManifest>,
    /// What a notifier carries (`[notifier]`): required for plugins that
    /// export the `notifier` entrypoint and forbidden for every other
    /// plugin; see [`NotifierManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifier: Option<NotifierManifest>,
    /// Notification types the plugin raises through `NOTIFY`
    /// (`[[notifications.types]]`).
    #[serde(default, skip_serializing_if = "NotificationsManifest::is_default")]
    pub notifications: NotificationsManifest,
    /// How the plugin serves the library publicly (`[ingress]`): required
    /// for plugins that export the `ingress` entrypoint and forbidden for
    /// every other plugin; see [`IngressManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingress: Option<IngressManifest>,
    /// The guided setup the plugin offers (`[provisioning]`): required for
    /// plugins that export the `provisioning` entrypoint and forbidden for
    /// every other plugin; see [`ProvisioningManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisioning: Option<ProvisioningManifest>,
    /// Custom metrics dataset bindings (`[[metrics.datasets]]`):
    /// `env.<BINDING>.writeDataPoint(...)`, as Workers Analytics Engine.
    #[serde(default, skip_serializing_if = "MetricsManifest::is_default")]
    pub metrics: MetricsManifest,
    /// What an observability destination carries (`[observability]`):
    /// required for plugins that export the `observabilityDestination`
    /// entrypoint and forbidden for every other plugin; see
    /// [`ObservabilityManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observability: Option<ObservabilityManifest>,
    /// Model tasks the plugin serves and calls (`[ai]`); see
    /// [`AiManifest`].
    #[serde(default, skip_serializing_if = "AiManifest::is_default")]
    pub ai: AiManifest,
    /// The theme the package holds (`[theme]`): required when
    /// `runtime = "data"` and forbidden otherwise; see [`ThemeManifest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<ThemeManifest>,
    /// Declared network capability (consent has no Wrangler analogue).
    pub capabilities: CapabilitiesManifest,
    /// Optional CLI schema advertised to `bookclerk plugins <id>` (from
    /// `bookclerk-plugin-abi::CliSchema`). Requires the `Cli` entrypoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<CliSchema>,
    /// Optional Bookclerk-as-IdP client templates (`[[oidc.clients]]`).
    #[serde(default, skip_serializing_if = "OidcManifest::is_empty")]
    pub oidc: OidcManifest,
}

impl Eq for PluginManifest {}

/// `[theme]`: where a theme package keeps its theme.
///
/// The document's own rules are in the `bookclerk-theme` crate; this table
/// only says which file it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeManifest {
    /// The theme document: a relative path of plain segments ending in
    /// `.json`.
    pub file: String,
}

/// Longest `[theme].file`, in bytes.
const MAX_THEME_FILE_BYTES: usize = 200;

/// Top-level keys a `runtime = "data"` manifest may have.
const DATA_KEYS: [&str; 9] = [
    "api_version",
    "id",
    "name",
    "description",
    "version",
    "logo",
    "runtime",
    "theme",
    "capabilities",
];

/// Whether a `[theme].file` stays inside the package: segments of letters,
/// digits, `.`, `_` and `-` joined with `/`, none starting with a dot,
/// ending in `.json`.
fn is_theme_file(path: &str) -> bool {
    path.len() <= MAX_THEME_FILE_BYTES
        && path.ends_with(".json")
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// `[[oidc.clients]]` install-time OIDC AS templates.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OidcManifest {
    /// Client templates materialized when this plugin is installed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<OidcClientToml>,
}

impl OidcManifest {
    /// True when no clients are declared.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }
}

/// One `[[oidc.clients]]` row (snake_case TOML).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OidcClientToml {
    /// OAuth `client_id`.
    pub client_id: String,
    /// Operator-facing card title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    /// Path appended to the plugin origin.
    pub callback_path: String,
    /// Public PKCE when true (default).
    #[serde(default = "default_true")]
    pub public_client: bool,
    /// Scopes for first materialization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_scopes: Vec<String>,
    /// Whether new rows may issue refresh tokens (default true).
    #[serde(default = "default_true")]
    pub issue_refresh_token: bool,
    /// Dotted config key for the player origin.
    pub origin_config_key: String,
}

/// Serde default for `public_client` and `issue_refresh_token`.
fn default_true() -> bool {
    true
}

impl PluginManifest {
    /// The declared `[media]` in its wire shape; empty lists when the table
    /// is left out (only valid for plugins that are neither storefronts
    /// nor metadata providers).
    #[must_use]
    pub fn media_support(&self) -> bookclerk_plugin_abi::MediaSupport {
        self.media
            .as_ref()
            .map(MediaManifest::to_wire)
            .unwrap_or_default()
    }

    /// How this plugin's store credentials may be shared between
    /// instances: the declared `credentials`, or
    /// [`CredentialSharing::SingleKeeper`] when it is left out.
    #[must_use]
    pub fn credential_sharing(&self) -> CredentialSharing {
        self.credentials.unwrap_or_default()
    }

    /// True when the manifest itself declares a Python workerd guest.
    ///
    /// Python means any of: `main_module` ending in `.py`, or a `[[modules]]`
    /// row with `type = "python"` or a `.py` load-set key. An explicit `path`
    /// is that key; `name` is the key only when `path` is omitted. Compatibility
    /// flags are not evidence. A `.py` file that exists only on disk is not a
    /// declaration: check and materialize reject it.
    ///
    /// # Returns
    ///
    /// `true` when Python flags are required and Pyodide consent hosts apply
    /// for outbound guests.
    #[must_use]
    pub fn declares_python(&self) -> bool {
        if self.runtime != PluginRuntimeKind::Workerd {
            return false;
        }
        if let Some(w) = self.workerd.as_ref() {
            if w.main_module.to_ascii_lowercase().ends_with(".py") {
                return true;
            }
        }
        self.modules.iter().any(|module| {
            if module.module_type.eq_ignore_ascii_case("python") {
                return true;
            }
            let key = if module.path.is_empty() {
                module.name.as_str()
            } else {
                module.path.as_str()
            };
            key.to_ascii_lowercase().ends_with(".py")
        })
    }

    /// Validates every `[[kv_namespaces]]` row: namespace grammar and limits
    /// within the ABI caps.
    ///
    /// # Errors
    ///
    /// Names the first row with a malformed namespace or an out-of-range limit.
    fn validate_kv_namespaces(&self) -> Result<()> {
        for (i, row) in self.kv_namespaces.iter().enumerate() {
            let namespace = row.namespace_name();
            if !is_valid_queue_name(&namespace) {
                return Err(Error::message(format!(
                    "plugin.toml: kv_namespaces[{i}].namespace `{namespace}` must be \
                     `[a-z0-9][a-z0-9._-]*` and at most {MAX_QUEUE_NAME_LEN} chars"
                )));
            }
            if row.max_value_bytes == 0 || row.max_value_bytes > MAX_KV_VALUE_BYTES {
                return Err(Error::message(format!(
                    "plugin.toml: kv_namespaces[{i}].max_value_bytes must be \
                     1..={MAX_KV_VALUE_BYTES}"
                )));
            }
            if row.max_keys == 0 || row.max_keys > MAX_KV_KEYS {
                return Err(Error::message(format!(
                    "plugin.toml: kv_namespaces[{i}].max_keys must be 1..={MAX_KV_KEYS}"
                )));
            }
        }
        Ok(())
    }

    /// Validates `[queues]`: queue-name grammar, reserved prefixes, one
    /// consumer per queue, bounded batch / retry knobs, and a dead-letter
    /// queue that is a different, unreserved queue.
    ///
    /// # Errors
    ///
    /// Names the first producer or consumer row that breaks one of those rules.
    fn validate_queues(&self) -> Result<()> {
        for (i, producer) in self.queues.producers.iter().enumerate() {
            validate_queue_name(&format!("queues.producers[{i}].queue"), &producer.queue)?;
            if producer.binding.trim().is_empty() {
                return Err(Error::message(format!(
                    "plugin.toml: queues.producers[{i}].binding is required"
                )));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for (i, consumer) in self.queues.consumers.iter().enumerate() {
            validate_queue_name(&format!("queues.consumers[{i}].queue"), &consumer.queue)?;
            if !seen.insert(consumer.queue.as_str()) {
                return Err(Error::message(format!(
                    "plugin.toml: queues.consumers[{i}].queue `{}` is duplicated",
                    consumer.queue
                )));
            }
            if consumer.max_batch_size == 0 || consumer.max_batch_size > MAX_QUEUE_BATCH_SIZE {
                return Err(Error::message(format!(
                    "plugin.toml: queues.consumers[{i}].max_batch_size must be \
                     1..={MAX_QUEUE_BATCH_SIZE}"
                )));
            }
            if consumer.max_batch_timeout > MAX_QUEUE_BATCH_TIMEOUT_SECS {
                return Err(Error::message(format!(
                    "plugin.toml: queues.consumers[{i}].max_batch_timeout must be at most \
                     {MAX_QUEUE_BATCH_TIMEOUT_SECS} seconds"
                )));
            }
            if consumer.max_retries > MAX_QUEUE_RETRIES {
                return Err(Error::message(format!(
                    "plugin.toml: queues.consumers[{i}].max_retries must be at most \
                     {MAX_QUEUE_RETRIES}"
                )));
            }
            if consumer.retry_delay > MAX_QUEUE_RETRY_DELAY_SECS {
                return Err(Error::message(format!(
                    "plugin.toml: queues.consumers[{i}].retry_delay must be at most \
                     {MAX_QUEUE_RETRY_DELAY_SECS} seconds"
                )));
            }
            if consumer.max_concurrency == Some(0) {
                return Err(Error::message(format!(
                    "plugin.toml: queues.consumers[{i}].max_concurrency must be at least 1"
                )));
            }
            validate_message_retention(
                &format!("queues.consumers[{i}]"),
                consumer.message_retention_period,
            )?;
            if let Some(dlq) = &consumer.dead_letter_queue {
                validate_queue_name(&format!("queues.consumers[{i}].dead_letter_queue"), dlq)?;
                if dlq == &consumer.queue {
                    return Err(Error::message(format!(
                        "plugin.toml: queues.consumers[{i}].dead_letter_queue must differ \
                         from the consumed queue"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Spawn/load error when the manifest declares a surface the host cannot
    /// run yet.
    ///
    /// Every manifest surface is implemented today (`[[kv_namespaces]]` and
    /// `[queues]` included); the hook stays so a future declared-but-unbuilt
    /// table can refuse load with "not implemented yet" without touching the
    /// spawn sites.
    ///
    /// # Returns
    ///
    /// The first unimplemented surface, or `None` when load may continue.
    #[must_use]
    pub fn unimplemented_surface(&self) -> Option<String> {
        None
    }

    /// Operator settings schema declared by `[[settings]]`.
    ///
    /// # Returns
    ///
    /// The declared entries in order; empty when the plugin takes no
    /// operator settings.
    #[must_use]
    pub fn settings_schema(&self) -> SettingsSchema {
        SettingsSchema::new(self.settings.clone())
    }

    /// `describe().configOptions` derived from `[[settings]]`.
    ///
    /// A guest whose `describe()` returns a non-empty list must return this
    /// list; an empty list means "use the manifest".
    #[must_use]
    pub fn config_options(&self) -> Vec<ConfigOption> {
        self.settings_schema().config_options()
    }

    /// Resolves the declared host bindings into one flat view.
    ///
    /// # Returns
    ///
    /// [`BindingCapabilities`] with one flag per named-binding table and the
    /// `[[databases]]` binding names in declaration order.
    #[must_use]
    pub fn bindings(&self) -> BindingCapabilities {
        BindingCapabilities {
            config: self.vars.is_some(),
            secrets: self.secrets.is_some(),
            plugin_kv: !self.kv_namespaces.is_empty(),
            work_fs: self.work_fs.is_some(),
            oauth: self.oauth.is_some(),
            sockets: self.sockets.is_some(),
            webhooks: !self.webhooks.is_empty(),
            databases: self.databases.iter().map(|d| d.binding.clone()).collect(),
            buckets: self.buckets.iter().map(|b| b.binding.clone()).collect(),
            metrics_datasets: self
                .metrics
                .datasets
                .iter()
                .map(|d| d.binding.clone())
                .collect(),
            host_env: self
                .capabilities
                .host_env
                .as_ref()
                .map(|env| env.names.clone())
                .unwrap_or_default(),
            host_files: self
                .capabilities
                .host_files
                .as_ref()
                .map(|files| files.paths.clone())
                .unwrap_or_default(),
        }
    }

    /// True when the plugin exports `entrypoint`.
    #[must_use]
    pub fn has_entrypoint(&self, entrypoint: Entrypoint) -> bool {
        self.entrypoints.contains(&entrypoint)
    }

    /// True when the default entrypoint has an `event(batch)` trigger.
    #[must_use]
    pub fn consumes_events(&self) -> bool {
        !self.events.consumers.is_empty()
    }

    /// True when the default entrypoint has a `job(controller)` trigger.
    #[must_use]
    pub fn runs_jobs(&self) -> bool {
        !self.triggers.jobs.is_empty()
    }

    /// True when the default entrypoint has a `scheduled(controller)`
    /// trigger (`[triggers] crons`).
    #[must_use]
    pub fn runs_crons(&self) -> bool {
        !self.triggers.crons.is_empty()
    }

    /// True when the plugin declares one of the [`REGISTRY_ENTRYPOINTS`].
    #[must_use]
    pub fn has_registry_entrypoint(&self) -> bool {
        REGISTRY_ENTRYPOINTS
            .into_iter()
            .any(|entrypoint| self.has_entrypoint(entrypoint))
    }

    /// True when the plugin declares any publishable event type.
    #[must_use]
    pub fn produces_events(&self) -> bool {
        !self.events.producers.is_empty()
    }

    /// True when the default entrypoint has a `queue(batch)` trigger.
    #[must_use]
    pub fn consumes_queues(&self) -> bool {
        !self.queues.consumers.is_empty()
    }

    /// True when the plugin declares any queue send binding.
    #[must_use]
    pub fn produces_queues(&self) -> bool {
        !self.queues.producers.is_empty()
    }

    /// Queue names the default entrypoint consumes (`[[queues.consumers]]`).
    #[must_use]
    pub fn queue_consumer_names(&self) -> Vec<String> {
        self.queues
            .consumers
            .iter()
            .map(|c| c.queue.clone())
            .collect()
    }

    /// Queue names this plugin may send to (`[[queues.producers]]`),
    /// deduplicated in declaration order.
    #[must_use]
    pub fn queue_producer_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for producer in &self.queues.producers {
            if !names.contains(&producer.queue) {
                names.push(producer.queue.clone());
            }
        }
        names
    }

    /// Handler families this plugin belongs to, in
    /// [`PluginFamily::ALL`] priority order.
    ///
    /// A plugin joins the `Source` / `Output` / `Database` / `Ingress` families through
    /// the matching named entrypoint and the `Integration` family through
    /// event consumers, queue consumers, crons, `RemoteLibrary`, `Cli`,
    /// `Oidc`, `Metadata`, `Covers`, `MetadataFiles`, `Notifier`, `Ai` or
    /// `ObservabilityDestination`.
    ///
    /// Job triggers make a plugin an integration only when it has no
    /// `storefront`, `storage`, `databaseAdapter` or `ingress` entrypoint. Beside one of
    /// those, jobs run on that entrypoint's session (the host's `stream_copy`
    /// job runs on the storage guest's destination session), so the plugin
    /// stays in that one family and a deployment registers it there instead
    /// of as an integration.
    ///
    /// # Returns
    ///
    /// Deduplicated families; never empty for a validated manifest.
    #[must_use]
    pub fn families(&self) -> Vec<PluginFamily> {
        let mut out = Vec::new();
        for family in PluginFamily::ALL {
            let member = match family {
                PluginFamily::Source => self.has_entrypoint(Entrypoint::Storefront),
                PluginFamily::Output => self.has_entrypoint(Entrypoint::Storage),
                PluginFamily::Database => self.has_entrypoint(Entrypoint::DatabaseAdapter),
                PluginFamily::Ingress => self.has_entrypoint(Entrypoint::Ingress),
                PluginFamily::Theme => self.theme.is_some(),
                PluginFamily::Integration => {
                    self.consumes_events()
                        || self.consumes_queues()
                        || (self.runs_jobs() && !self.has_registry_entrypoint())
                        || self.runs_crons()
                        || self.has_entrypoint(Entrypoint::RemoteLibrary)
                        || self.has_entrypoint(Entrypoint::Oidc)
                        || self.has_entrypoint(Entrypoint::Metadata)
                        || self.has_entrypoint(Entrypoint::MediaDownload)
                        || self.has_entrypoint(Entrypoint::MetadataFiles)
                        || self.has_entrypoint(Entrypoint::Notifier)
                        || self.has_entrypoint(Entrypoint::Ai)
                        || self.has_entrypoint(Entrypoint::ObservabilityDestination)
                        || (self.has_entrypoint(Entrypoint::Cli) && !self.has_registry_entrypoint())
                }
            };
            if member {
                out.push(family);
            }
        }
        out
    }

    /// Primary handler family: the first of [`Self::families`].
    ///
    /// Picks the `config.toml` settings prefix (`database.*` > `sources.*` >
    /// `output.*` > `ingress.*` > `integrations.*`) and the API grouping.
    ///
    /// # Returns
    ///
    /// The highest-priority family; `Integration` for a manifest with no
    /// entrypoint (only reachable before validation).
    #[must_use]
    pub fn primary_family(&self) -> PluginFamily {
        self.families()
            .into_iter()
            .next()
            .unwrap_or(PluginFamily::Integration)
    }

    /// Event types this plugin may publish (from `[[events.producers]]`).
    #[must_use]
    pub fn producer_types(&self) -> Vec<String> {
        self.events
            .producers
            .iter()
            .map(|p| p.event_type.clone())
            .collect()
    }

    /// Typed capability declaration this manifest implies.
    ///
    /// Guests return exactly this value from `describe()` so the host's
    /// widening check (manifest vs describe vs grant) is a plain equality
    /// comparison. Native Rust guests typically call it on the manifest
    /// embedded with `include_str!("../plugin.toml")`.
    ///
    /// # Returns
    ///
    /// Entrypoints, event consumers/producers, job types, database binding
    /// names, and named binding names (`CONFIG`, `SECRETS`, `WORK_FS`,
    /// `OAUTH`, KV, event, and queue bindings) in manifest order.
    #[must_use]
    pub fn capabilities(&self) -> PluginCapabilities {
        PluginCapabilities {
            entrypoints: self.entrypoints.clone(),
            consumes: self
                .events
                .consumers
                .iter()
                .map(|c| EventConsumerSpec {
                    event_type: c.event_type.clone(),
                    schema_versions: c.schema_versions.clone(),
                    supports_suspend: c.supports_suspend,
                })
                .collect(),
            produces: self.producer_types(),
            jobs: self.triggers.jobs.clone(),
            crons: self
                .triggers
                .crons
                .iter()
                .map(|c| c.as_str().to_owned())
                .collect(),
            databases: self.databases.iter().map(|d| d.binding.clone()).collect(),
            bindings: self.binding_names(),
            queue_consumers: self.queue_consumer_names(),
            queue_producers: self.queue_producer_names(),
            sockets: self.sockets.is_some(),
            webhooks: !self.webhooks.is_empty(),
        }
    }

    /// Names of the non-database bindings this manifest exposes on `env`.
    ///
    /// # Returns
    ///
    /// `CONFIG` (when `[vars]` is present), the resolved `[secrets]`,
    /// `[work_fs]`, `[oauth]`, `[sockets]` names, `WEBHOOKS` (with `[[webhooks]]`),
    /// every `[[kv_namespaces]]` binding, every `[[buckets]]` binding,
    /// every `[[metrics.datasets]]` binding, every distinct `[[events.producers]]` binding, and every
    /// `[[queues.producers]]` binding, in that order.
    #[must_use]
    pub fn binding_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.vars.is_some() {
            names.push(CONFIG_BINDING.to_string());
        }
        if let Some(b) = &self.secrets {
            names.push(b.name_or(DEFAULT_SECRETS_BINDING).to_string());
        }
        if let Some(b) = &self.work_fs {
            names.push(b.name_or(DEFAULT_WORK_FS_BINDING).to_string());
        }
        if let Some(b) = &self.oauth {
            names.push(b.name_or(DEFAULT_OAUTH_BINDING).to_string());
        }
        if let Some(b) = &self.sockets {
            names.push(b.name_or(DEFAULT_SOCKETS_BINDING).to_string());
        }
        if !self.webhooks.is_empty() {
            names.push(crate::WEBHOOKS_BINDING.to_string());
        }
        for kv in &self.kv_namespaces {
            names.push(kv.name_or(DEFAULT_KV_BINDING).to_string());
        }
        for bucket in &self.buckets {
            names.push(bucket.binding.clone());
        }
        for dataset in &self.metrics.datasets {
            names.push(dataset.binding.clone());
        }
        for producer in &self.events.producers {
            let name = producer.binding_name().to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        for producer in &self.queues.producers {
            if !names.contains(&producer.binding) {
                names.push(producer.binding.clone());
            }
        }
        names
    }

    /// Returns domains for workerd network consent UI.
    ///
    /// IDNA-normalizes author domains and includes Pyodide CDN hosts when this
    /// is a Python + outbound guest. On normalization failure, falls back to
    /// filtering author domains individually (invalid entries dropped).
    ///
    /// # Returns
    ///
    /// Deduplicated host patterns suitable for operator consent display.
    #[must_use]
    pub fn consent_domains(&self) -> Vec<String> {
        crate::egress::consent_domains_for(self).unwrap_or_else(|_| {
            self.capabilities
                .network
                .domains
                .iter()
                .filter_map(|d| crate::egress::normalize_domain_pattern(d))
                .collect()
        })
    }

    /// Classifies the optional `logo` field after validation.
    ///
    /// # Returns
    ///
    /// `Ok(None)` when `logo` is unset; `Ok(Some(kind))` when valid.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] from [`crate::validate_logo`] when `logo` is set but
    /// invalid.
    pub fn logo_kind(&self) -> Result<Option<crate::LogoKind>> {
        match self.logo.as_deref() {
            None => Ok(None),
            Some(raw) => Ok(Some(crate::validate_logo(raw)?)),
        }
    }

    /// Parses and validates a `plugin.toml` document.
    ///
    /// Deserializes with `toml::from_str` then runs [`Self::validate`].
    ///
    /// # Arguments
    ///
    /// * `text` - Full UTF-8 contents of `plugin.toml`.
    ///
    /// # Returns
    ///
    /// A semantically validated [`PluginManifest`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::TomlDe`] on malformed TOML, or [`Error::Message`] from
    /// [`Self::validate`].
    ///
    /// # Examples
    ///
    /// ```
    /// use bookclerk_plugin_manifest::PluginManifest;
    ///
    /// let m = PluginManifest::parse(r#"
    /// api_version = 3
    /// id = "echo"
    /// runtime = "native"
    /// command = "./echo"
    /// entrypoints = ["cli"]
    ///
    /// [capabilities.network]
    /// mode = "deny"
    /// "#).unwrap();
    /// assert_eq!(m.id, "echo");
    /// ```
    pub fn parse(text: &str) -> Result<Self> {
        let m: Self = toml::from_str(text)?;
        m.validate()?;
        Ok(m)
    }

    /// Runs semantic validation after deserialize.
    ///
    /// The declared `version`, validated as a semantic version.
    ///
    /// Enrollment pins the settings schema under this version and refuses a
    /// plugin whose version is older than the pin, so the field is required
    /// even though the parser accepts its absence.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when `version` is missing or not semver.
    pub fn package_version(&self) -> Result<String> {
        bookclerk_plugin_abi::package_version::parse_package_version(
            self.version.as_deref().unwrap_or(""),
        )
        .map(|version| version.to_string())
        .map_err(|detail| Error::message(format!("plugin.toml: {detail}")))
    }

    /// Whether the package has code the host starts. A theme has none: it is
    /// never spawned, enrolled, deployed or asked for consent.
    #[must_use]
    pub fn runs_guest(&self) -> bool {
        match self.runtime {
            PluginRuntimeKind::Native | PluginRuntimeKind::Workerd => true,
            PluginRuntimeKind::Data => false,
        }
    }

    /// Checks `[theme]` against `runtime`, and that a package without a
    /// guest declares nothing only a guest could use.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when `[theme]` and `runtime = "data"` do
    /// not come together, the file path could leave the package, or another
    /// key or capability is declared.
    fn validate_theme(&self) -> Result<()> {
        let theme = match (&self.theme, self.runs_guest()) {
            (None, true) => return Ok(()),
            (Some(_), true) => {
                return Err(Error::message(
                    "plugin.toml: `[theme]` needs runtime = \"data\"",
                ))
            }
            (None, false) => {
                return Err(Error::message(
                    "plugin.toml: `[theme]` is required when runtime = \"data\"",
                ))
            }
            (Some(theme), false) => theme,
        };
        if !is_theme_file(&theme.file) {
            return Err(Error::message(
                "plugin.toml: `[theme].file` must be the relative path of a .json file in the package",
            ));
        }
        let declared = toml::Table::try_from(self)
            .map_err(|err| Error::message(format!("plugin.toml: {err}")))?;
        let mut others: Vec<&str> = declared
            .keys()
            .map(String::as_str)
            .filter(|key| !DATA_KEYS.contains(key))
            .collect();
        others.sort_unstable();
        if let Some(key) = others.first() {
            return Err(Error::message(format!(
                "plugin.toml: `{key}` is not allowed when runtime = \"data\" (a theme has no code, settings or bindings)"
            )));
        }
        let network = &self.capabilities.network;
        if *network != NetworkCapabilities::default()
            || self.capabilities.host_env.is_some()
            || self.capabilities.host_files.is_some()
            || self.capabilities.gpu.is_some()
        {
            return Err(Error::message(
                "plugin.toml: `[capabilities]` may only say network.mode = \"deny\" when runtime = \"data\"",
            ));
        }
        Ok(())
    }

    /// Checks the `[metadata]` table against the plugin's entrypoints and
    /// settings, then its own values ([`MetadataManifest::validate`]).
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a plugin without the `metadata`
    /// entrypoint declares the table, when `account` is declared without
    /// the `storefront` entrypoint or a `type = "account"` setting, or when
    /// a value is out of range.
    fn validate_metadata(&self) -> Result<()> {
        let Some(metadata) = &self.metadata else {
            return Ok(());
        };
        if !self.has_entrypoint(Entrypoint::Metadata) {
            return Err(Error::message(
                "plugin.toml: `[metadata]` needs the `metadata` entrypoint",
            ));
        }
        if metadata.account.is_some() {
            if !self.has_entrypoint(Entrypoint::Storefront) {
                return Err(Error::message(
                    "plugin.toml: `[metadata].account` needs the `storefront` entrypoint (the account is one this plugin connects)",
                ));
            }
            if !self
                .settings
                .iter()
                .any(|s| s.kind == bookclerk_plugin_abi::SettingKind::Account)
            {
                return Err(Error::message(
                    "plugin.toml: `[metadata].account` needs a `type = \"account\"` entry in [[settings]]",
                ));
            }
        }
        metadata.validate()
    }

    /// Checks the `[source_ids]` table against the plugin's entrypoints and
    /// its labels.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a plugin that reports no books has
    /// the table, or a label breaks [`SourceIdsManifest::validate`].
    fn validate_source_ids(&self) -> Result<()> {
        let Some(source_ids) = &self.source_ids else {
            return Ok(());
        };
        if ![
            Entrypoint::Storefront,
            Entrypoint::Metadata,
            Entrypoint::MetadataFiles,
        ]
        .into_iter()
        .any(|e| self.has_entrypoint(e))
        {
            return Err(Error::message(
                "plugin.toml: `[source_ids]` needs the `storefront`, `metadata` or `metadataFiles` entrypoint",
            ));
        }
        source_ids.validate()
    }

    /// Checks the `[acquire]` table against the plugin's entrypoints and its
    /// ranges.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a plugin without the `storefront`
    /// entrypoint declares the table, or a value is out of range
    /// ([`AcquireManifest::validate`]).
    fn validate_acquire(&self) -> Result<()> {
        let Some(acquire) = &self.acquire else {
            return Ok(());
        };
        if !self.has_entrypoint(Entrypoint::Storefront) {
            return Err(Error::message(
                "plugin.toml: `[acquire]` needs the `storefront` entrypoint",
            ));
        }
        acquire.validate()
    }

    /// Checks the `[media]` table against the plugin's entrypoints.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a storefront or metadata provider has
    /// no table or an empty `works` or `lists`, when another plugin has one,
    /// when a list names `unspecified`, or when `fetches` is declared by a
    /// metadata provider or names a carrier `lists` does not.
    fn validate_media(&self) -> Result<()> {
        let storefront = self.has_entrypoint(Entrypoint::Storefront);
        let metadata = self.has_entrypoint(Entrypoint::Metadata);
        let Some(media) = &self.media else {
            if storefront || metadata {
                return Err(Error::message(
                    "plugin.toml: `[media]` is required for a plugin with the `storefront` or \
                     `metadata` entrypoint (declare `works` and `lists`)",
                ));
            }
            return Ok(());
        };
        if !storefront && !metadata {
            return Err(Error::message(
                "plugin.toml: `[media]` needs the `storefront` or `metadata` entrypoint",
            ));
        }
        if media.works.is_empty() {
            return Err(Error::message("plugin.toml: `[media].works` is empty"));
        }
        if media.lists.is_empty() {
            return Err(Error::message("plugin.toml: `[media].lists` is empty"));
        }
        if media
            .works
            .contains(&bookclerk_plugin_abi::WorkKind::Unspecified)
        {
            return Err(Error::message(
                "plugin.toml: `[media].works` names `unspecified`",
            ));
        }
        let unspecified = bookclerk_plugin_abi::MediaKind::Unspecified;
        if media.lists.contains(&unspecified) {
            return Err(Error::message(
                "plugin.toml: `[media].lists` names `unspecified`",
            ));
        }
        if media.fetches.contains(&unspecified) {
            return Err(Error::message(
                "plugin.toml: `[media].fetches` names `unspecified`",
            ));
        }
        if !storefront && !media.fetches.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[media].fetches` needs the `storefront` entrypoint",
            ));
        }
        if let Some(kind) = media.fetches.iter().find(|k| !media.lists.contains(k)) {
            return Err(Error::message(format!(
                "plugin.toml: `[media].fetches` names `{}`, which `lists` does not",
                kind.wire_name()
            )));
        }
        // The wire rules are the same; run them so the two cannot drift.
        bookclerk_plugin_abi::validate_media_support(&media.to_wire(), storefront, metadata)
            .map_err(|err| Error::message(format!("plugin.toml: `[media]`: {err}")))
    }

    /// Checks the `[ingress]` table against the plugin's entrypoints.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when an `ingress` plugin has no table or
    /// another plugin has one.
    fn validate_ingress(&self) -> Result<()> {
        match (
            self.has_entrypoint(Entrypoint::Ingress),
            self.ingress.is_some(),
        ) {
            (true, false) => Err(Error::message(
                "plugin.toml: `[ingress]` is required for a plugin with the `ingress` \
                 entrypoint (set `kind` to \"relay\" or \"direct\")",
            )),
            (false, true) => Err(Error::message(
                "plugin.toml: `[ingress]` needs the `ingress` entrypoint",
            )),
            (true, true) | (false, false) => Ok(()),
        }
    }

    /// Checks the `[metadata_files]` table against the plugin's entrypoints.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a `metadataFiles` plugin has no
    /// dialects or another plugin has the table, or when a dialect has a bad
    /// or repeated id, no name, no file names or suffixes, a malformed or
    /// repeated name or suffix, no fields, a repeated field or credit role,
    /// or credit roles without `credits` (or `credits` without roles).
    fn validate_metadata_files(&self) -> Result<()> {
        let exported = self.has_entrypoint(Entrypoint::MetadataFiles);
        let Some(table) = &self.metadata_files else {
            if exported {
                return Err(Error::message(
                    "plugin.toml: `[metadata_files]` is required for a plugin with the \
                     `metadataFiles` entrypoint (declare at least one dialect)",
                ));
            }
            return Ok(());
        };
        if !exported {
            return Err(Error::message(
                "plugin.toml: `[metadata_files]` needs the `metadataFiles` entrypoint",
            ));
        }
        if table.dialects.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[metadata_files].dialects` is empty",
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut claimed = std::collections::BTreeSet::new();
        for (i, dialect) in table.dialects.iter().enumerate() {
            let row = format!("plugin.toml: metadata_files.dialects[{i}]");
            if !bookclerk_plugin_abi::metadata_files::is_dialect_id(&dialect.id) {
                return Err(Error::message(format!(
                    "{row}.id `{}` is not an identifier ([a-z][a-z0-9_]{{0,63}})",
                    dialect.id
                )));
            }
            if !ids.insert(dialect.id.as_str()) {
                return Err(Error::message(format!(
                    "plugin.toml: metadata_files dialect id `{}` is declared twice",
                    dialect.id
                )));
            }
            if dialect.name.trim().is_empty() {
                return Err(Error::message(format!("{row}.name is required")));
            }
            if dialect.file_names.is_empty() && dialect.suffixes.is_empty() {
                return Err(Error::message(format!(
                    "{row} declares no `file_names` or `suffixes`"
                )));
            }
            for name in &dialect.file_names {
                if !is_ascii_file_name(name) {
                    return Err(Error::message(format!(
                        "{row}.file_names entry `{name}` is not a plain ASCII file name"
                    )));
                }
            }
            for suffix in &dialect.suffixes {
                if suffix.len() < 2 || !suffix.starts_with('.') || !is_ascii_file_name(suffix) {
                    return Err(Error::message(format!(
                        "{row}.suffixes entry `{suffix}` must start with `.` and be a plain \
                         ASCII file name"
                    )));
                }
            }
            for name in dialect.file_names.iter().chain(&dialect.suffixes) {
                if !claimed.insert(name.to_ascii_lowercase()) {
                    return Err(Error::message(format!(
                        "plugin.toml: metadata_files `{name}` is claimed twice"
                    )));
                }
            }
            if dialect.fields.is_empty() {
                return Err(Error::message(format!("{row}.fields is empty")));
            }
            let mut fields = std::collections::BTreeSet::new();
            for field in &dialect.fields {
                if !fields.insert(field.wire_name()) {
                    return Err(Error::message(format!(
                        "{row}.fields names `{}` twice",
                        field.wire_name()
                    )));
                }
            }
            let mut roles = std::collections::BTreeSet::new();
            for role in &dialect.credit_roles {
                if !roles.insert(role.wire_name()) {
                    return Err(Error::message(format!(
                        "{row}.credit_roles names `{}` twice",
                        role.wire_name()
                    )));
                }
            }
            let credits = dialect
                .fields
                .contains(&bookclerk_plugin_abi::MetadataField::Credits);
            if credits && dialect.credit_roles.is_empty() {
                return Err(Error::message(format!(
                    "{row}.credit_roles is empty but `fields` names `credits`"
                )));
            }
            if !credits && !dialect.credit_roles.is_empty() {
                return Err(Error::message(format!(
                    "{row}.credit_roles needs `credits` in `fields`"
                )));
            }
        }
        Ok(())
    }

    /// Checks the `[notifier]` table against the plugin's entrypoints.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a `notifier` plugin has no table or
    /// another plugin has one, or when the table has no or repeated
    /// destinations, formats without `text` or repeated, address fields
    /// without a `personal` destination (or a `personal` one without
    /// fields), a bad, repeated or unlabelled address field, no required
    /// field, too many fields, or `account_mail` without a personal
    /// `email` field.
    fn validate_notifier(&self) -> Result<()> {
        let exported = self.has_entrypoint(Entrypoint::Notifier);
        let Some(table) = &self.notifier else {
            if exported {
                return Err(Error::message(
                    "plugin.toml: `[notifier]` is required for a plugin with the `notifier` \
                     entrypoint",
                ));
            }
            return Ok(());
        };
        if !exported {
            return Err(Error::message(
                "plugin.toml: `[notifier]` needs the `notifier` entrypoint",
            ));
        }
        if table.destinations.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[notifier].destinations` is empty",
            ));
        }
        let mut kinds = std::collections::BTreeSet::new();
        for kind in &table.destinations {
            if !kinds.insert(*kind) {
                return Err(Error::message(
                    "plugin.toml: `[notifier].destinations` names a kind twice",
                ));
            }
        }
        let mut formats = std::collections::BTreeSet::new();
        for format in &table.formats {
            if !formats.insert(*format) {
                return Err(Error::message(
                    "plugin.toml: `[notifier].formats` names a format twice",
                ));
            }
        }
        if !formats.contains(&NotifierFormat::Text) {
            return Err(Error::message(
                "plugin.toml: `[notifier].formats` must include `text`",
            ));
        }
        for (i, kind) in table.delivery_reports.iter().enumerate() {
            if table.delivery_reports[..i].contains(kind) {
                return Err(Error::message(
                    "plugin.toml: `[notifier].delivery_reports` names a kind twice",
                ));
            }
        }
        let personal = table.sends_to(NotifierDestination::Personal);
        if personal && table.address_fields.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[notifier]` sends to `personal` destinations but declares no \
                 `[[notifier.address_fields]]`",
            ));
        }
        if !personal && !table.address_fields.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[[notifier.address_fields]]` needs `personal` in \
                 `[notifier].destinations`",
            ));
        }
        if table.address_fields.len() > MAX_NOTIFIER_ADDRESS_FIELDS {
            return Err(Error::message(format!(
                "plugin.toml: `[[notifier.address_fields]]` declares more than \
                 {MAX_NOTIFIER_ADDRESS_FIELDS} fields"
            )));
        }
        let mut keys = std::collections::BTreeSet::new();
        for (i, field) in table.address_fields.iter().enumerate() {
            let row = format!("plugin.toml: notifier.address_fields[{i}]");
            if !bookclerk_plugin_abi::notifications::is_notification_type_id(&field.key) {
                return Err(Error::message(format!(
                    "{row}.key `{}` is not an identifier ([a-z][a-z0-9_]{{0,63}})",
                    field.key
                )));
            }
            if !keys.insert(field.key.as_str()) {
                return Err(Error::message(format!(
                    "plugin.toml: notifier address field `{}` is declared twice",
                    field.key
                )));
            }
            if field.label.trim().is_empty() {
                return Err(Error::message(format!("{row}.label is required")));
            }
        }
        if personal && !table.address_fields.iter().any(|f| f.required) {
            return Err(Error::message(
                "plugin.toml: `[[notifier.address_fields]]` needs at least one required field",
            ));
        }
        if table.account_mail
            && !table
                .address_fields
                .iter()
                .any(|f| f.key == "email" && f.required && !f.secret)
        {
            return Err(Error::message(
                "plugin.toml: `[notifier].account_mail` needs a required, non-secret `email` \
                 address field",
            ));
        }
        Ok(())
    }

    /// Checks the `[[notifications.types]]` rows.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] for more than [`MAX_NOTIFICATION_TYPES`]
    /// rows, a bad or repeated id, an `account` audience, or a blank,
    /// multi-line or over-long title.
    fn validate_notification_types(&self) -> Result<()> {
        let types = &self.notifications.types;
        if types.len() > MAX_NOTIFICATION_TYPES {
            return Err(Error::message(format!(
                "plugin.toml: `[[notifications.types]]` declares more than \
                 {MAX_NOTIFICATION_TYPES} types"
            )));
        }
        let mut ids = std::collections::BTreeSet::new();
        for (i, row_type) in types.iter().enumerate() {
            let row = format!("plugin.toml: notifications.types[{i}]");
            if !bookclerk_plugin_abi::notifications::is_notification_type_id(&row_type.id) {
                return Err(Error::message(format!(
                    "{row}.id `{}` is not an identifier ([a-z][a-z0-9_]{{0,63}})",
                    row_type.id
                )));
            }
            if !ids.insert(row_type.id.as_str()) {
                return Err(Error::message(format!(
                    "plugin.toml: notification type `{}` is declared twice",
                    row_type.id
                )));
            }
            match row_type.audience {
                bookclerk_plugin_abi::NotificationAudience::Operational
                | bookclerk_plugin_abi::NotificationAudience::Patron => {}
                bookclerk_plugin_abi::NotificationAudience::Account => {
                    return Err(Error::message(format!(
                        "{row}.audience `account` is reserved to Bookclerk"
                    )));
                }
            }
            let title = row_type.title.as_str();
            let max_title = usize::try_from(bookclerk_plugin_abi::MAX_NOTIFICATION_TITLE_BYTES)
                .unwrap_or(usize::MAX);
            if title.trim().is_empty()
                || title.len() > max_title
                || title.chars().any(char::is_control)
            {
                return Err(Error::message(format!(
                    "{row}.title must be one line of 1 to {max_title} bytes"
                )));
            }
        }
        Ok(())
    }

    /// Whether the plugin can reach any network: an outbound mode, a fetch
    /// or TCP grant, or a setting whose value names a destination.
    #[must_use]
    pub fn reaches_network(&self) -> bool {
        let network = &self.capabilities.network;
        network.mode == NetworkMode::Outbound
            || !network.domains.is_empty()
            || !network.tcp.is_empty()
            || !network.address_cidrs.is_empty()
            || self
                .settings
                .iter()
                .any(|setting| setting.network.is_some())
    }

    /// Checks the `[[metrics.datasets]]` rows: at most
    /// [`MAX_METRICS_DATASETS`], each dataset, blob and double name
    /// `[a-z][a-z0-9_]*` of at most [`MAX_DATASET_NAME_LEN`] bytes, unique
    /// dataset names, at most [`MAX_DATASET_FIELDS`] blobs and doubles,
    /// no name given twice in a row, no double named `data_points` (the
    /// host's own counter) or `double<N>` (an undeclared double's name),
    /// and units of printable ASCII of at most
    /// [`MAX_DATASET_UNIT_LEN`] bytes. Binding names are checked with the
    /// other bindings.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] for the first rule broken.
    fn validate_metrics_datasets(&self) -> Result<()> {
        let datasets = &self.metrics.datasets;
        if datasets.len() > MAX_METRICS_DATASETS {
            return Err(Error::message(format!(
                "plugin.toml: [[metrics.datasets]] lists {} datasets; max is \
                 {MAX_METRICS_DATASETS}",
                datasets.len()
            )));
        }
        let mut names = std::collections::HashSet::new();
        for (index, row) in datasets.iter().enumerate() {
            let at = format!("plugin.toml: [metrics.datasets][{index}]");
            if !is_valid_dataset_name(&row.dataset) {
                return Err(Error::message(format!(
                    "{at} dataset must be `[a-z][a-z0-9_]*` and at most \
                     {MAX_DATASET_NAME_LEN} chars"
                )));
            }
            if !names.insert(row.dataset.as_str()) {
                return Err(Error::message(format!("{at} dataset is duplicated")));
            }
            if row.blobs.len() > MAX_DATASET_FIELDS {
                return Err(Error::message(format!(
                    "{at} names {} blobs; max is {MAX_DATASET_FIELDS}",
                    row.blobs.len()
                )));
            }
            if row.doubles.len() > MAX_DATASET_FIELDS {
                return Err(Error::message(format!(
                    "{at} declares {} doubles; max is {MAX_DATASET_FIELDS}",
                    row.doubles.len()
                )));
            }
            let mut blobs = std::collections::HashSet::new();
            for blob in &row.blobs {
                if !is_valid_dataset_name(blob) {
                    return Err(Error::message(format!(
                        "{at} blob names must be `[a-z][a-z0-9_]*` and at most \
                         {MAX_DATASET_NAME_LEN} chars"
                    )));
                }
                if !blobs.insert(blob.as_str()) {
                    return Err(Error::message(format!("{at} names a blob twice")));
                }
            }
            let mut doubles = std::collections::HashSet::new();
            for double in &row.doubles {
                if !is_valid_dataset_name(&double.name) {
                    return Err(Error::message(format!(
                        "{at} double names must be `[a-z][a-z0-9_]*` and at most \
                         {MAX_DATASET_NAME_LEN} chars"
                    )));
                }
                if double.name == DATASET_POINTS_METRIC {
                    return Err(Error::message(format!(
                        "{at} double name `{DATASET_POINTS_METRIC}` is reserved for the \
                         host's point counter"
                    )));
                }
                if double
                    .name
                    .strip_prefix("double")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                {
                    return Err(Error::message(format!(
                        "{at} double name `{}` is reserved for undeclared doubles",
                        double.name
                    )));
                }
                if !doubles.insert(double.name.as_str()) {
                    return Err(Error::message(format!("{at} names a double twice")));
                }
                if double.unit.len() > MAX_DATASET_UNIT_LEN
                    || !double.unit.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(Error::message(format!(
                        "{at} double units must be printable ASCII of at most \
                         {MAX_DATASET_UNIT_LEN} chars"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Checks the `[observability]` table against the plugin's entrypoints
    /// and keeps an observability destination to that one job.
    ///
    /// A destination receives the library's redacted logs, traces and
    /// metrics, so it may not be anything else: it exports only
    /// `observabilityDestination` (and `provisioning` for a guided setup),
    /// consumes and produces no events or queues, runs no jobs or crons,
    /// serves no webhooks or sockets, raises no notifications, calls no
    /// models, and binds a database or bucket only when it has no network access at
    /// all, so what it keeps cannot leave the machine through it.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] for the first rule broken.
    fn validate_observability(&self) -> Result<()> {
        let exported = self.has_entrypoint(Entrypoint::ObservabilityDestination);
        let table = match (exported, &self.observability) {
            (true, None) => {
                return Err(Error::message(
                    "plugin.toml: `[observability]` is required for a plugin with the \
                     `observabilityDestination` entrypoint",
                ))
            }
            (false, Some(_)) => {
                return Err(Error::message(
                    "plugin.toml: `[observability]` needs the `observabilityDestination` \
                     entrypoint",
                ))
            }
            (false, None) => return Ok(()),
            (true, Some(table)) => table,
        };
        if table.signals.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[observability].signals` is empty",
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        if !table.signals.iter().all(|signal| seen.insert(*signal)) {
            return Err(Error::message(
                "plugin.toml: `[observability].signals` names a signal twice",
            ));
        }
        if table.encoding == ObservabilityEncodingKind::Records
            && (table.store || table.signals != [ObservabilitySignalKind::Logs])
        {
            return Err(Error::message(
                "plugin.toml: `encoding = \"records\"` carries only `logs`, and not to a store",
            ));
        }
        let cap = bookclerk_plugin_abi::MAX_OBSERVABILITY_BATCH_BYTES;
        if !(MIN_OBSERVABILITY_BATCH_BYTES..=cap).contains(&table.max_batch_bytes) {
            return Err(Error::message(format!(
                "plugin.toml: `[observability].max_batch_bytes` must be \
                 {MIN_OBSERVABILITY_BATCH_BYTES}..={cap}"
            )));
        }
        if !(1..=MAX_OBSERVABILITY_BATCH_RECORDS).contains(&table.max_batch_records) {
            return Err(Error::message(format!(
                "plugin.toml: `[observability].max_batch_records` must be \
                 1..={MAX_OBSERVABILITY_BATCH_RECORDS}"
            )));
        }
        if !(MIN_OBSERVABILITY_RECORD_BYTES..=table.max_batch_bytes)
            .contains(&table.max_record_bytes)
        {
            return Err(Error::message(format!(
                "plugin.toml: `[observability].max_record_bytes` must be \
                 {MIN_OBSERVABILITY_RECORD_BYTES}..=max_batch_bytes"
            )));
        }
        if !(1..=MAX_OBSERVABILITY_FLUSH_SECONDS).contains(&table.flush_interval) {
            return Err(Error::message(format!(
                "plugin.toml: `[observability].flush_interval` must be \
                 1..={MAX_OBSERVABILITY_FLUSH_SECONDS}"
            )));
        }
        if self.entrypoints.iter().any(|entrypoint| {
            !matches!(
                entrypoint,
                Entrypoint::ObservabilityDestination | Entrypoint::Provisioning
            )
        }) {
            return Err(Error::message(
                "plugin.toml: an observability destination exports only \
                 `observabilityDestination` (and `provisioning`)",
            ));
        }
        let other_work = self.consumes_events()
            || !self.events.producers.is_empty()
            || self.consumes_queues()
            || !self.queues.producers.is_empty()
            || self.runs_jobs()
            || self.runs_crons()
            || !self.webhooks.is_empty()
            || self.sockets.is_some()
            || !self.notifications.types.is_empty()
            || !self.ai.calls.is_empty();
        if other_work {
            return Err(Error::message(
                "plugin.toml: an observability destination takes no events, queues, jobs, \
                 crons, webhooks, sockets, notifications or model calls",
            ));
        }
        if (!self.databases.is_empty() || !self.buckets.is_empty()) && self.reaches_network() {
            return Err(Error::message(
                "plugin.toml: an observability destination binds a database or bucket only \
                 with no network access",
            ));
        }
        if table.store && (self.buckets.is_empty() || self.reaches_network()) {
            return Err(Error::message(
                "plugin.toml: an observability store binds a bucket and reaches no network",
            ));
        }
        if !table.store && table.sends(ObservabilitySignalKind::DataPoints) {
            return Err(Error::message(
                "plugin.toml: only an observability store (`store = true`) takes `data_points`",
            ));
        }
        if table.store && table.sends(ObservabilitySignalKind::Tail) {
            return Err(Error::message(
                "plugin.toml: an observability store does not take `tail`",
            ));
        }
        Ok(())
    }

    /// Checks the `[provisioning]` table against the plugin's entrypoints
    /// and settings.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a `provisioning` plugin has no table
    /// or another plugin has one, or when the provider, grants, token URL,
    /// token permissions, inputs or outputs break their rules.
    fn validate_provisioning(&self) -> Result<()> {
        let exported = self.has_entrypoint(Entrypoint::Provisioning);
        let table = match (exported, &self.provisioning) {
            (true, None) => {
                return Err(Error::message(
                    "plugin.toml: `[provisioning]` is required for a plugin with the \
                     `provisioning` entrypoint",
                ))
            }
            (false, Some(_)) => {
                return Err(Error::message(
                    "plugin.toml: `[provisioning]` needs the `provisioning` entrypoint",
                ))
            }
            (false, None) => return Ok(()),
            (true, Some(table)) => table,
        };
        let provider = table.provider.as_bytes();
        let provider_ok = matches!(provider.first(), Some(b'a'..=b'z'))
            && provider.len() <= 32
            && provider
                .iter()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
        if !provider_ok {
            return Err(Error::message(
                "plugin.toml: `[provisioning].provider` must match ^[a-z][a-z0-9-]{0,31}$",
            ));
        }
        let mut grants = std::collections::BTreeSet::new();
        if table.grants.is_empty() || !table.grants.iter().all(|grant| grants.insert(*grant)) {
            return Err(Error::message(
                "plugin.toml: `[provisioning].grants` must list each grant kind once and not \
                 be empty",
            ));
        }
        if let Some(url) = &table.token_url {
            if !url.starts_with("https://")
                || url.len() > MAX_PROVISIONING_TOKEN_URL_BYTES
                || url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(Error::message(
                    "plugin.toml: `[provisioning].token_url` must be an https:// URL",
                ));
            }
        }
        let permissions_ok = table.token_permissions.len() <= MAX_PROVISIONING_PERMISSIONS
            && table.token_permissions.iter().all(|line| {
                !line.trim().is_empty()
                    && line.chars().count() <= MAX_PROVISIONING_PERMISSION_CHARS
                    && !line.chars().any(char::is_control)
            });
        if !permissions_ok {
            return Err(Error::message(format!(
                "plugin.toml: `[provisioning].token_permissions` takes at most \
                 {MAX_PROVISIONING_PERMISSIONS} non-empty lines of at most \
                 {MAX_PROVISIONING_PERMISSION_CHARS} characters"
            )));
        }
        let kind_of = |key: &str| {
            self.settings
                .iter()
                .find(|setting| setting.key == key)
                .map(|setting| setting.kind)
        };
        let mut seen = std::collections::BTreeSet::new();
        for key in &table.inputs {
            let usable = matches!(
                kind_of(key),
                Some(
                    bookclerk_plugin_abi::SettingKind::String
                        | bookclerk_plugin_abi::SettingKind::Bool
                        | bookclerk_plugin_abi::SettingKind::Integer
                        | bookclerk_plugin_abi::SettingKind::Enum
                )
            );
            if !usable || !seen.insert(key) {
                return Err(Error::message(format!(
                    "plugin.toml: `[provisioning].inputs` entry `{key}` must be a declared \
                     setting that is not a secret or a table, listed once"
                )));
            }
        }
        if table.outputs.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[provisioning].outputs` must not be empty",
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for key in &table.outputs {
            let usable = matches!(
                kind_of(key),
                Some(
                    bookclerk_plugin_abi::SettingKind::String
                        | bookclerk_plugin_abi::SettingKind::Bool
                        | bookclerk_plugin_abi::SettingKind::Integer
                        | bookclerk_plugin_abi::SettingKind::Enum
                        | bookclerk_plugin_abi::SettingKind::Secret
                )
            );
            if !usable || !seen.insert(key) {
                return Err(Error::message(format!(
                    "plugin.toml: `[provisioning].outputs` entry `{key}` must be a declared \
                     setting that is not a table, listed once"
                )));
            }
        }
        Ok(())
    }

    /// The keys the plugin's guided setup may write, split into settings
    /// and secrets; `None` without `[provisioning]`.
    #[must_use]
    pub fn provision_outputs(&self) -> Option<bookclerk_plugin_abi::provision::ProvisionOutputs> {
        let table = self.provisioning.as_ref()?;
        let mut outputs = bookclerk_plugin_abi::provision::ProvisionOutputs::default();
        for key in &table.outputs {
            let secret = self.settings.iter().any(|setting| {
                setting.key == *key && setting.kind == bookclerk_plugin_abi::SettingKind::Secret
            });
            if secret {
                outputs.secrets.insert(key.clone());
            } else {
                outputs.settings.insert(key.clone());
            }
        }
        Some(outputs)
    }

    /// Checks the `[ai]` table against the plugin's entrypoints.
    ///
    /// The same rules, with the same messages, run in the TypeScript and
    /// Python author tools (`manifest-cases.json`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] when a plugin with the `ai` entrypoint
    /// serves no task or another plugin serves one, when either list names
    /// a task twice, or when a model plugin takes the id that names task
    /// aliases (`library`).
    fn validate_ai(&self) -> Result<()> {
        let exported = self.has_entrypoint(Entrypoint::Ai);
        if exported && self.ai.serves.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[ai].serves` is required for a plugin with the `ai` entrypoint",
            ));
        }
        if !exported && !self.ai.serves.is_empty() {
            return Err(Error::message(
                "plugin.toml: `[ai].serves` needs the `ai` entrypoint",
            ));
        }
        if exported && self.id == bookclerk_plugin_abi::ai::AI_ALIAS_NAMESPACE {
            return Err(Error::message(format!(
                "plugin.toml: a plugin with the `ai` entrypoint cannot have the id `{}`, which \
                 names task aliases",
                bookclerk_plugin_abi::ai::AI_ALIAS_NAMESPACE
            )));
        }
        for (list, tasks) in [("serves", &self.ai.serves), ("calls", &self.ai.calls)] {
            let mut seen = std::collections::HashSet::new();
            for task in tasks {
                if !seen.insert(*task) {
                    return Err(Error::message(format!(
                        "plugin.toml: `[ai].{list}` names the task `{}` twice",
                        task.wire_name()
                    )));
                }
            }
        }
        Ok(())
    }

    /// Whether the plugin may run models of `task` through its `AI`
    /// binding (`[ai].calls`).
    ///
    /// # Arguments
    ///
    /// * `task` - The task of the model a run names.
    ///
    /// # Returns
    ///
    /// True when the manifest declares the task.
    #[must_use]
    pub fn calls_ai_task(&self, task: bookclerk_plugin_abi::AiTask) -> bool {
        self.ai.calls.contains(&task)
    }

    /// Notification hosts a plugin that is not a notifier asks to reach.
    ///
    /// Nothing technical stops a plugin with a network grant from posting
    /// to a chat service itself, so the author check warns and the
    /// consent screen says the plugin can send messages outside Bookclerk.
    ///
    /// # Returns
    ///
    /// The declared domains and TCP grants (`host:port`) that reach a
    /// [`KNOWN_NOTIFICATION_HOSTS`] entry or an SMTP port, in declaration
    /// order; empty for a notifier.
    #[must_use]
    pub fn notification_hosts_requested(&self) -> Vec<String> {
        if self.has_entrypoint(Entrypoint::Notifier) {
            return Vec::new();
        }
        let network = &self.capabilities.network;
        let mut hits: Vec<String> = network
            .domains
            .iter()
            .filter(|domain| reaches_notification_host(domain))
            .cloned()
            .collect();
        for grant in &network.tcp {
            for port in &grant.ports {
                if SMTP_PORTS.contains(port) || reaches_notification_host(&grant.host) {
                    hits.push(format!("{}:{port}", grant.host));
                }
            }
        }
        hits
    }

    /// Checks id grammar, `api_version`, logo, description, runtime-specific
    /// required fields, and network domain rules (native forbid / workerd outbound
    /// require / IDNA).
    ///
    /// # Returns
    ///
    /// `Ok(())` when all rules pass.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Message`] describing the first failed rule.
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(Error::message("plugin.toml: `id` is required"));
        }
        // Validate the raw id (non-lossy): do not trim before grammar checks.
        crate::validate_plugin_id(&self.id)
            .map_err(|e| Error::message(format!("plugin.toml: {e}")))?;
        if self.api_version != bookclerk_plugin_abi::PRODUCT_API_VERSION {
            return Err(Error::message(format!(
                "plugin.toml: `api_version` must be {}",
                bookclerk_plugin_abi::PRODUCT_API_VERSION
            )));
        }
        if let Some(logo) = self.logo.as_deref() {
            let _ = crate::validate_logo(logo)?;
        }
        if let Some(description) = self.description.as_deref() {
            crate::validate_description(description)?;
        }
        self.validate_media()?;
        self.validate_source_ids()?;
        self.validate_acquire()?;
        crate::account_permissions::validate_account_permissions(
            &self.account_permissions,
            self.has_entrypoint(Entrypoint::Storefront),
        )?;
        self.validate_metadata()?;
        crate::validate_webhooks(&self.webhooks, |key| {
            self.settings
                .iter()
                .find(|setting| setting.key == key)
                .map(|setting| setting.kind)
        })?;
        self.validate_metadata_files()?;
        self.validate_notifier()?;
        self.validate_notification_types()?;
        self.validate_ingress()?;
        self.validate_provisioning()?;
        self.validate_observability()?;
        self.validate_ai()?;
        self.validate_theme()?;
        if !self.runs_guest() {
            // `validate_theme` allowed nothing the rules below are about.
            return Ok(());
        }
        if self.credentials.is_some() && !self.has_entrypoint(Entrypoint::Storefront) {
            return Err(Error::message(
                "plugin.toml: `credentials` needs the `storefront` entrypoint (only storefronts connect store accounts)",
            ));
        }
        for (i, client) in self.oidc.clients.iter().enumerate() {
            if client.client_id.trim().is_empty() {
                return Err(Error::message(format!(
                    "plugin.toml: oidc.clients[{i}].client_id is required"
                )));
            }
            if client.callback_path.trim().is_empty() || !client.callback_path.starts_with('/') {
                return Err(Error::message(format!(
                    "plugin.toml: oidc.clients[{i}].callback_path must start with `/`"
                )));
            }
            if client.origin_config_key.trim().is_empty() {
                return Err(Error::message(format!(
                    "plugin.toml: oidc.clients[{i}].origin_config_key is required"
                )));
            }
        }
        match self.runtime {
            PluginRuntimeKind::Native => {
                if self
                    .command
                    .as_ref()
                    .is_none_or(|c| c.as_os_str().is_empty())
                {
                    return Err(Error::message(
                        "plugin.toml: `command` is required when runtime = \"native\"",
                    ));
                }
            }
            PluginRuntimeKind::Data => {}
            PluginRuntimeKind::Workerd => {
                let Some(w) = self.workerd.as_ref() else {
                    return Err(Error::message(
                        "plugin.toml: `[workerd]` / runtime.workerd is required when runtime = \"workerd\"",
                    ));
                };
                if w.compatibility_date.trim().is_empty() {
                    return Err(Error::message(
                        "plugin.toml: workerd.compatibility_date is required",
                    ));
                }
                if w.main_module.trim().is_empty() {
                    return Err(Error::message(
                        "plugin.toml: workerd.main_module is required",
                    ));
                }
                crate::validate_author_compatibility_date(&w.compatibility_date)?;
                crate::validate_module_declarations(&w.main_module, &self.modules)?;
                crate::validate_author_compatibility_flags(
                    &w.compatibility_flags,
                    self.declares_python(),
                )?;
            }
        }
        if self.sockets.is_some() && self.capabilities.network.mode != NetworkMode::Outbound {
            return Err(Error::message(
                "plugin.toml: [sockets] needs capabilities.network.mode = \"outbound\" \
                 (every socket URL must pass the network grant)",
            ));
        }
        if self.runtime == PluginRuntimeKind::Native
            && !self.capabilities.network.domains.is_empty()
        {
            return Err(Error::message(
                "plugin.toml: capabilities.network.domains is only valid for runtime = \"workerd\" \
                 (native guests use capabilities.network.tcp for mediated connect(); omit domains)",
            ));
        }
        // A workerd guest reaches the network through `fetch` (`domains`), a
        // host-held `tls://` stream (`tcp`) or the server a network setting
        // names; outbound needs one of them.
        if self.runtime == PluginRuntimeKind::Workerd
            && self.capabilities.network.mode == NetworkMode::Outbound
            && self.capabilities.network.domains.is_empty()
            && self.capabilities.network.tcp.is_empty()
            && !self
                .settings
                .iter()
                .any(|setting| setting.network.is_some())
        {
            return Err(Error::message(
                "plugin.toml: capabilities.network.domains, tcp or a network setting is \
                 required when runtime = \"workerd\" and mode = \"outbound\"",
            ));
        }
        for domain in &self.capabilities.network.domains {
            if crate::egress::normalize_domain_pattern(domain).is_none() {
                return Err(Error::message(format!(
                    "plugin.toml: capabilities.network.domains entry `{domain}` is not a valid \
                     hostname with an optional `:port` (IDNA ToASCII failed, percent-encoded \
                     host, a port on `*`, or a port that is not 1-65535 in plain digits)"
                )));
            }
        }
        for tcp in &self.capabilities.network.tcp {
            if crate::egress::normalize_tcp_host(&tcp.host).is_none() {
                return Err(Error::message(format!(
                    "plugin.toml: capabilities.network.tcp host `{}` is not a valid hostname \
                     (`*` is a fetch grant only)",
                    tcp.host
                )));
            }
            if tcp.ports.is_empty() {
                return Err(Error::message(format!(
                    "plugin.toml: capabilities.network.tcp host `{}` must declare at least one port",
                    tcp.host
                )));
            }
        }
        for cidr in &self.capabilities.network.address_cidrs {
            crate::address::CidrGrant::parse(cidr).map_err(|err| {
                Error::message(format!(
                    "plugin.toml: capabilities.network.address_cidrs entry `{cidr}`: {err}"
                ))
            })?;
        }
        if let Some(own) = &self.capabilities.network.own_user_agent {
            validate_own_user_agent(self.capabilities.network.mode, own)?;
        }
        if let Some(env) = &self.capabilities.host_env {
            validate_host_env(env)?;
        }
        if let Some(files) = &self.capabilities.host_files {
            validate_host_files(files)?;
        }
        if let Some(media) = &self.capabilities.media_hosts {
            validate_media_hosts(media)?;
        }
        if let Some(gpu) = &self.capabilities.gpu {
            validate_gpu(self.runtime, gpu)?;
        }
        if self.entrypoints.is_empty()
            && !self.consumes_events()
            && !self.consumes_queues()
            && !self.runs_jobs()
            && !self.runs_crons()
        {
            return Err(Error::message(
                "plugin.toml: declare at least one of `entrypoints`, `[[events.consumers]]`, \
                 `[[queues.consumers]]`, `[triggers].jobs`, or `[triggers].crons`",
            ));
        }
        {
            let mut seen = std::collections::HashSet::new();
            for entrypoint in &self.entrypoints {
                if !seen.insert(*entrypoint) {
                    return Err(Error::message(format!(
                        "plugin.toml: entrypoints entry `{}` is duplicated",
                        entrypoint.wire_name()
                    )));
                }
            }
        }
        if self.cli.is_some() && !self.has_entrypoint(Entrypoint::Cli) {
            return Err(Error::message(
                "plugin.toml: `[cli]` requires `\"cli\"` in `entrypoints`",
            ));
        }
        self.settings_schema()
            .validate(self.vars.is_some(), self.secrets.is_some())
            .map_err(|err| Error::message(format!("plugin.toml: [[settings]] {err}")))?;
        if !self.oidc.is_empty() && !self.has_entrypoint(Entrypoint::Oidc) {
            return Err(Error::message(
                "plugin.toml: `[[oidc.clients]]` requires `\"oidc\"` in `entrypoints`",
            ));
        }
        {
            if self.databases.len() > MAX_DATABASE_BINDINGS {
                return Err(Error::message(format!(
                    "plugin.toml: [[databases]] lists {} bindings; max is {MAX_DATABASE_BINDINGS}",
                    self.databases.len()
                )));
            }
            if self.buckets.len() > MAX_BUCKET_BINDINGS {
                return Err(Error::message(format!(
                    "plugin.toml: [[buckets]] lists {} bindings; max is {MAX_BUCKET_BINDINGS}",
                    self.buckets.len()
                )));
            }
            self.validate_metrics_datasets()?;
            let mut seen = std::collections::HashSet::new();
            for db in &self.databases {
                let name = db.binding.as_str();
                if !is_valid_database_binding_name(name) {
                    return Err(Error::message(format!(
                        "plugin.toml: [[databases]] binding `{name}` must be \
                         `[A-Z][A-Z0-9_]*` and at most {MAX_DATABASE_BINDING_NAME_LEN} chars"
                    )));
                }
                if name == NETWORK_BINDING {
                    return Err(Error::message(
                        "plugin.toml: [[databases]] binding `NETWORK` is reserved for the network \
                         grant",
                    ));
                }
                if name == HOST_ENV_BINDING || name == HOST_FILES_BINDING {
                    return Err(Error::message(format!(
                        "plugin.toml: [[databases]] binding `{name}` is reserved for the host \
                         grants"
                    )));
                }
                if !seen.insert(name) {
                    return Err(Error::message(format!(
                        "plugin.toml: [[databases]] binding `{name}` is duplicated"
                    )));
                }
            }
            // Row index, not the binding text. The text can be an oauth name,
            // and an error that includes it is logged as clear text.
            let mut named: Vec<(&str, &str, usize)> = Vec::new();
            if let Some(b) = &self.secrets {
                named.push(("secrets", b.name_or(DEFAULT_SECRETS_BINDING), 0));
            }
            if let Some(b) = &self.work_fs {
                if self.runtime == PluginRuntimeKind::Workerd {
                    return Err(Error::message(
                        "plugin.toml: [work_fs] is not available to a workerd plugin: the host has \
                         no file store to hand it. Use [[buckets]] for files and [[databases]] or \
                         [[kv_namespaces]] for state",
                    ));
                }
                named.push(("work_fs", b.name_or(DEFAULT_WORK_FS_BINDING), 0));
            }
            if let Some(b) = &self.oauth {
                named.push(("oauth", b.name_or(DEFAULT_OAUTH_BINDING), 0));
            }
            if let Some(b) = &self.sockets {
                named.push(("sockets", b.name_or(DEFAULT_SOCKETS_BINDING), 0));
            }
            if !self.notifications.types.is_empty() {
                named.push(("notifications", NOTIFY_BINDING, 0));
            } else if self
                .notifier
                .as_ref()
                .is_some_and(|n| !n.delivery_reports.is_empty())
            {
                named.push(("notifier.delivery_reports", NOTIFY_BINDING, 0));
            }
            if !self.ai.calls.is_empty() {
                named.push(("ai", AI_BINDING, 0));
            }
            if !self.bindings.library.is_default() {
                named.push(("bindings.library", LIBRARY_BINDING, 0));
            }
            if !self.bindings.activity.is_default() {
                named.push(("bindings.activity", ACTIVITY_BINDING, 0));
            }
            if !self.bindings.discover.is_default() {
                named.push(("bindings.discover", DISCOVER_BINDING, 0));
            }
            if self.bindings.patrons.is_some() {
                named.push(("bindings.patrons", PATRONS_BINDING, 0));
            }
            if !self.webhooks.is_empty() {
                named.push(("webhooks", crate::WEBHOOKS_BINDING, 0));
            }
            for (index, b) in self.kv_namespaces.iter().enumerate() {
                named.push(("kv_namespaces", b.name_or(DEFAULT_KV_BINDING), index));
            }
            for (index, b) in self.buckets.iter().enumerate() {
                named.push(("buckets", b.binding.as_str(), index));
            }
            for (index, d) in self.metrics.datasets.iter().enumerate() {
                named.push(("metrics.datasets", d.binding.as_str(), index));
            }
            for (index, p) in self.events.producers.iter().enumerate() {
                named.push(("events.producers", p.binding_name(), index));
            }
            for (index, p) in self.queues.producers.iter().enumerate() {
                named.push(("queues.producers", p.binding.as_str(), index));
            }
            for &(table, name, index) in &named {
                if !is_valid_database_binding_name(name) {
                    return Err(Error::message(format!(
                        "plugin.toml: [{table}][{index}] binding must be `[A-Z][A-Z0-9_]*`"
                    )));
                }
                if matches!(
                    table,
                    "kv_namespaces" | "buckets" | "metrics.datasets" | "queues.producers"
                ) && matches!(
                    name,
                    CONFIG_BINDING
                        | DEFAULT_SECRETS_BINDING
                        | DEFAULT_EVENTS_BINDING
                        | DEFAULT_WORK_FS_BINDING
                        | DEFAULT_OAUTH_BINDING
                ) {
                    return Err(Error::message(format!(
                        "plugin.toml: [{table}][{index}] binding collides with another binding"
                    )));
                }
                // `ORIGIN` is the relay ingress binding, which the SDKs
                // install over any bucket of that name.
                if (table == "buckets" && name == "ORIGIN")
                    || name == CONFIG_BINDING
                    || name == NETWORK_BINDING
                    || name == HOST_ENV_BINDING
                    || name == HOST_FILES_BINDING
                    || seen.contains(name)
                {
                    return Err(Error::message(format!(
                        "plugin.toml: [{table}][{index}] binding collides with another binding"
                    )));
                }
            }
            for &(table, name, index) in &named {
                if table != "events.producers" && !seen.insert(name) {
                    return Err(Error::message(format!(
                        "plugin.toml: [{table}][{index}] binding collides with another binding"
                    )));
                }
            }
            // Producers may share one publisher binding, but `env.SOCKETS`
            // is its own property and cannot take a publisher's name, nor
            // `EVENTS`, which the SDKs' generated `Env` always carries when
            // the plugin publishes.
            if let Some(b) = &self.sockets {
                let name = b.name_or(DEFAULT_SOCKETS_BINDING);
                let producers = &self.events.producers;
                if !producers.is_empty()
                    && (name == DEFAULT_EVENTS_BINDING
                        || producers.iter().any(|p| p.binding_name() == name))
                {
                    return Err(Error::message(
                        "plugin.toml: [sockets][0] binding collides with another binding",
                    ));
                }
            }
        }
        // Crons fire through the integration registry, and a deployment
        // spawns a storefront, storage or database adapter in its own
        // registry instead, so a schedule there would never fire.
        if self.runs_crons() {
            for entrypoint in REGISTRY_ENTRYPOINTS {
                if self.has_entrypoint(entrypoint) {
                    return Err(Error::message(format!(
                        "plugin.toml: `[triggers].crons` cannot be combined with the `{}` \
                         entrypoint; put the schedule in a separate integration plugin",
                        entrypoint.wire_name()
                    )));
                }
            }
        }
        if self.triggers.crons.len() > MAX_CRON_TRIGGERS {
            return Err(Error::message(format!(
                "plugin.toml: triggers.crons has {} entries; at most {MAX_CRON_TRIGGERS} are allowed",
                self.triggers.crons.len()
            )));
        }
        {
            let mut seen = std::collections::HashSet::new();
            for (i, cron) in self.triggers.crons.iter().enumerate() {
                if !seen.insert(cron.as_str()) {
                    return Err(Error::message(format!(
                        "plugin.toml: triggers.crons[{i}] `{cron}` is duplicated"
                    )));
                }
            }
        }
        for (i, job) in self.triggers.jobs.iter().enumerate() {
            if !is_snake_case_type(job) {
                return Err(Error::message(format!(
                    "plugin.toml: triggers.jobs[{i}] `{job}` must be snake_case `[a-z][a-z0-9_]*`"
                )));
            }
        }
        for (i, sub) in self.events.consumers.iter().enumerate() {
            if sub.event_type.trim().is_empty() {
                return Err(Error::message(format!(
                    "plugin.toml: events.consumers[{i}].type is required"
                )));
            }
            if !is_snake_case_type(&sub.event_type) {
                return Err(Error::message(format!(
                    "plugin.toml: events.consumers[{i}].type `{}` must be \
                     snake_case `[a-z][a-z0-9_]*`",
                    sub.event_type
                )));
            }
            if sub.schema_versions.is_empty() {
                return Err(Error::message(format!(
                    "plugin.toml: events.consumers[{i}].schema_versions must not be empty"
                )));
            }
            let class = sub.resource_class.trim();
            if !class.is_empty() && class != "network" {
                return Err(Error::message(format!(
                    "plugin.toml: events.consumers[{i}].resource_class \
                     `{class}` is not supported (only `network`)"
                )));
            }
            validate_message_retention(
                &format!("events.consumers[{i}]"),
                sub.message_retention_period,
            )?;
            validate_event_scope_fields(i, sub)?;
        }
        {
            let mut seen = std::collections::HashSet::new();
            for (i, producer) in self.events.producers.iter().enumerate() {
                if !is_snake_case_type(&producer.event_type) {
                    return Err(Error::message(format!(
                        "plugin.toml: events.producers[{i}].type `{}` must be \
                         snake_case `[a-z][a-z0-9_]*`",
                        producer.event_type
                    )));
                }
                if !seen.insert(producer.event_type.as_str()) {
                    return Err(Error::message(format!(
                        "plugin.toml: events.producers[{i}].type `{}` is duplicated",
                        producer.event_type
                    )));
                }
                if is_host_event_type(&producer.event_type) {
                    return Err(Error::message(format!(
                        "plugin.toml: events.producers[{i}].type `{}` is emitted by the host \
                         (after a source's acquire handler returns); plugins may consume it \
                         but not publish it",
                        producer.event_type
                    )));
                }
                validate_scope_reason(
                    &format!("plugin.toml: events.producers[{i}]"),
                    producer.required,
                    producer.reason.as_deref(),
                )?;
            }
        }
        self.bindings.validate()?;
        self.validate_queues()?;
        if let Some(codes) = &self.link_codes {
            codes.validate(self)?;
        }
        self.validate_kv_namespaces()?;
        Ok(())
    }

    /// Resolves the process path to spawn for this guest.
    ///
    /// # Returns
    ///
    /// `Some(command)` for native guests; `None` for workerd (the host
    /// resolves the `bookclerk-workerd` helper beside itself) and for
    /// packages with no guest.
    #[must_use]
    pub fn spawn_command(&self) -> Option<&PathBuf> {
        match self.runtime {
            PluginRuntimeKind::Native => self.command.as_ref(),
            PluginRuntimeKind::Workerd => None, // host resolves bookclerk-workerd
            PluginRuntimeKind::Data => None,
        }
    }

    /// Maps the manifest's runtime and network mode to an OS jail network need.
    ///
    /// Native-behind-workerd guests are nested under `NetPolicy::Deny`; they
    /// must use the SDK socket capability, not ambient `AF_INET`. Direct-native
    /// diagnostics still map `mode = "outbound"` to
    /// [`JailNetworkNeed::Outbound`]. Fetch hostname allowlists (`domains`)
    /// remain workerd-only. `[oauth]` changes nothing here: browser sign-in is
    /// served by the host and handed to the guest's `loginRequest`, so no guest
    /// binds a listener. A workerd guest reports [`JailNetworkNeed::None`]: its
    /// egress leaves as tunnels the host checks, so its jail needs no IP reach.
    ///
    /// # Returns
    ///
    /// The jail network need the host should apply when spawning the guest.
    #[must_use]
    pub fn jail_network_need(&self) -> JailNetworkNeed {
        if self.runtime != PluginRuntimeKind::Native {
            return JailNetworkNeed::None;
        }
        match self.capabilities.network.mode {
            NetworkMode::Deny => JailNetworkNeed::None,
            NetworkMode::Outbound => JailNetworkNeed::Outbound,
        }
    }
}

/// Checks `[capabilities.network.own_user_agent]`.
///
/// # Errors
///
/// Returns an error when the network mode is `deny`, the host list is empty,
/// too long or holds an invalid pattern or `*`, or the reason is empty, too
/// long or holds control characters.
fn validate_own_user_agent(mode: NetworkMode, own: &OwnUserAgent) -> Result<()> {
    const FIELD: &str = "plugin.toml: capabilities.network.own_user_agent";
    if mode == NetworkMode::Deny {
        return Err(Error::message(format!("{FIELD} needs mode = \"outbound\"")));
    }
    if own.hosts.is_empty() || own.hosts.len() > MAX_OWN_USER_AGENT_HOSTS {
        return Err(Error::message(format!(
            "{FIELD}.hosts must list between 1 and {MAX_OWN_USER_AGENT_HOSTS} hosts"
        )));
    }
    for host in &own.hosts {
        // A comma would split the host in the list a native guest receives
        // (`BOOKCLERK_OWN_USER_AGENT_HOSTS`), so it is refused here, before
        // and after IDNA (which maps some Unicode commas to `,`).
        if host.contains(',') || crate::egress::normalize_own_user_agent_host(host).is_none() {
            return Err(Error::message(format!(
                "{FIELD}.hosts entry `{host}` is not a valid hostname or `*.` wildcard \
                 (`*` is not allowed)"
            )));
        }
    }
    validate_consent_reason(FIELD, &own.reason)
}

/// Checks a consent `reason` at `field`: one line of 1 to
/// [`MAX_OWN_USER_AGENT_REASON_CHARS`] characters.
///
/// # Errors
///
/// Returns an error when the reason is empty, too long or holds control
/// characters.
fn validate_consent_reason(field: &str, reason: &str) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty()
        || reason.chars().count() > MAX_OWN_USER_AGENT_REASON_CHARS
        || reason.chars().any(char::is_control)
    {
        return Err(Error::message(format!(
            "{field}.reason must be one line of 1 to {MAX_OWN_USER_AGENT_REASON_CHARS} characters"
        )));
    }
    Ok(())
}

/// Most publishers one `[[events.consumers]]` row may name in `from`.
pub const MAX_EVENT_PUBLISHERS: usize = 16;

/// Checks a row's consent `reason` at `field`, which a required row must
/// give.
///
/// # Errors
///
/// Returns an error when a required row has no reason, or the reason is
/// empty, too long or holds control characters.
pub(crate) fn validate_scope_reason(
    field: &str,
    required: bool,
    reason: Option<&str>,
) -> Result<()> {
    match reason {
        Some(reason) => validate_consent_reason(field, reason),
        None if required => Err(Error::message(format!(
            "{field} is required, so it needs a reason"
        ))),
        None => Ok(()),
    }
}

/// Checks the consent fields of the `[[events.consumers]]` row `index`.
///
/// # Errors
///
/// Returns an error for a required row with no reason, an invalid reason,
/// `identity` on an event that never names anyone, or a `from` that is on a
/// host event, too long, repeats a plugin or holds an invalid plugin key.
fn validate_event_scope_fields(index: usize, row: &EventConsumer) -> Result<()> {
    let field = format!("plugin.toml: events.consumers[{index}]");
    validate_scope_reason(&field, row.required, row.reason.as_deref())?;
    if let Some(identity) = &row.identity {
        validate_scope_reason(
            &format!("{field}.identity"),
            identity.required,
            identity.reason.as_deref(),
        )?;
    }
    let host_area = crate::ScopeArea::of_host_event(&row.event_type);
    if row.identity.is_some() && host_area.as_ref().is_some_and(|area| !area.has_identity()) {
        return Err(Error::message(format!(
            "{field}.identity: `{}` never names anyone",
            row.event_type
        )));
    }
    if row.identity.is_none() {
        let filter = row.filter.as_ref().and_then(serde_json::Value::as_object);
        let named = crate::event_identity_fields(&row.event_type)
            .iter()
            .find(|key| filter.is_some_and(|filter| filter.contains_key(**key)));
        if let Some(key) = named {
            return Err(Error::message(format!(
                "{field}.filter: `{key}` says who the event is about, so the row needs `identity`"
            )));
        }
    }
    if row.from.is_empty() {
        return Ok(());
    }
    if host_area.is_some() {
        return Err(Error::message(format!(
            "{field}.from is only for events plugins publish; the host publishes `{}`",
            row.event_type
        )));
    }
    if row.from.len() > MAX_EVENT_PUBLISHERS {
        return Err(Error::message(format!(
            "{field}.from must list at most {MAX_EVENT_PUBLISHERS} plugins"
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for plugin in &row.from {
        crate::validate_publisher_key(plugin)
            .map_err(|err| Error::message(format!("{field}.from: {err}")))?;
        if !seen.insert(plugin.as_str()) {
            return Err(Error::message(format!(
                "{field}.from lists `{plugin}` more than once"
            )));
        }
    }
    Ok(())
}

/// Checks `[capabilities.host_env]`.
///
/// # Errors
///
/// Returns an error when the name list is empty, too long, repeats a name
/// or holds an invalid or reserved name, or the reason is invalid.
fn validate_host_env(env: &HostEnvCapability) -> Result<()> {
    const FIELD: &str = "plugin.toml: capabilities.host_env";
    if env.names.is_empty() || env.names.len() > MAX_HOST_ENV_NAMES {
        return Err(Error::message(format!(
            "{FIELD}.names must list between 1 and {MAX_HOST_ENV_NAMES} variables"
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in &env.names {
        if !is_valid_host_env_name(name) {
            return Err(Error::message(format!(
                "{FIELD}.names entry `{name}` must be `[A-Z_][A-Z0-9_]*`, at most \
                 {MAX_HOST_ENV_NAME_LEN} bytes, and not start with `{RESERVED_HOST_ENV_PREFIX}`"
            )));
        }
        if !seen.insert(name.as_str()) {
            return Err(Error::message(format!(
                "{FIELD}.names lists `{name}` more than once"
            )));
        }
    }
    validate_consent_reason(FIELD, &env.reason)
}

/// Checks `[capabilities.host_files]`.
///
/// # Errors
///
/// Returns an error when the path list is empty, too long, repeats a path
/// or holds a path that is not a usable [`crate::HostPath`], or the reason is
/// invalid.
fn validate_host_files(files: &HostFilesCapability) -> Result<()> {
    const FIELD: &str = "plugin.toml: capabilities.host_files";
    if files.paths.is_empty() || files.paths.len() > MAX_HOST_FILE_PATHS {
        return Err(Error::message(format!(
            "{FIELD}.paths must list between 1 and {MAX_HOST_FILE_PATHS} paths"
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for path in &files.paths {
        if !is_valid_host_file_path(path) {
            return Err(Error::message(format!(
                "{FIELD}.paths entry `{path}` must be `~/<path>`, an `xdg-config`, `xdg-data`, \
                 `xdg-cache`, `xdg-documents`, `xdg-download` or `xdg-music` folder, `/<path>` \
                 or `C:/<path>`, with no empty, `.` or `..` part, at most \
                 {MAX_HOST_FILE_PATH_LEN} bytes, and not inside a protected system folder"
            )));
        }
        if !seen.insert(path.as_str()) {
            return Err(Error::message(format!(
                "{FIELD}.paths lists `{path}` more than once"
            )));
        }
    }
    validate_consent_reason(FIELD, &files.reason)
}

/// Checks `[capabilities.gpu]`.
///
/// # Errors
///
/// Returns an error when the plugin is not a native one, whose isolate has
/// no way to reach a graphics card, or the reason is invalid.
fn validate_gpu(runtime: PluginRuntimeKind, gpu: &GpuCapability) -> Result<()> {
    const FIELD: &str = "plugin.toml: capabilities.gpu";
    match runtime {
        PluginRuntimeKind::Native => validate_consent_reason(FIELD, &gpu.reason),
        // A package of files alone is refused before this, by the theme rules.
        PluginRuntimeKind::Workerd | PluginRuntimeKind::Data => Err(Error::message(format!(
            "{FIELD} needs runtime = \"native\"; a workerd plugin cannot use a graphics card"
        ))),
    }
}

/// Checks `[capabilities.media_hosts]`.
///
/// # Errors
///
/// Returns an error when the host list is empty, too long, repeats a host or
/// holds an invalid pattern or `*`, or the reason is invalid.
fn validate_media_hosts(media: &MediaHostsCapability) -> Result<()> {
    const FIELD: &str = "plugin.toml: capabilities.media_hosts";
    if media.hosts.is_empty() || media.hosts.len() > MAX_MEDIA_HOSTS {
        return Err(Error::message(format!(
            "{FIELD}.hosts must list between 1 and {MAX_MEDIA_HOSTS} hosts"
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for host in &media.hosts {
        if host.contains(',') || crate::egress::normalize_media_host(host).is_none() {
            return Err(Error::message(format!(
                "{FIELD}.hosts entry `{host}` must be a hostname or `*.` wildcard \
                 (`*` is not allowed)"
            )));
        }
        if !seen.insert(host.as_str()) {
            return Err(Error::message(format!(
                "{FIELD}.hosts lists `{host}` more than once"
            )));
        }
    }
    validate_consent_reason(FIELD, &media.reason)
}

/// Rejects an invalid or host-reserved queue name at `field`.
///
/// # Errors
///
/// When `name` breaks the queue grammar or uses a reserved prefix.
fn validate_queue_name(field: &str, name: &str) -> Result<()> {
    if !is_valid_queue_name(name) {
        return Err(Error::message(format!(
            "plugin.toml: {field} `{name}` must be `[a-z0-9][a-z0-9._-]*` and at most \
             {MAX_QUEUE_NAME_LEN} chars"
        )));
    }
    if is_reserved_queue_name(name) {
        return Err(Error::message(format!(
            "plugin.toml: {field} `{name}` uses a host-reserved prefix (`core.`, `node.`)"
        )));
    }
    Ok(())
}

/// True for `[a-z][a-z0-9_]*` event / command type names.
pub(crate) fn is_snake_case_type(name: &str) -> bool {
    !name.is_empty()
        && name.chars().enumerate().all(|(j, c)| {
            if j == 0 {
                c.is_ascii_lowercase()
            } else {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
            }
        })
}

/// OS jail network capability derived from the manifest's runtime and network mode.
///
/// Produced by [`PluginManifest::jail_network_need`]. Distinct from isolate
/// hostname allowlists ([`crate::EgressPolicy`]), which apply only inside
/// workerd.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JailNetworkNeed {
    /// No IP sockets: `mode = "deny"` on native, and every workerd guest.
    None,
    /// Native `outbound`, with or without `[oauth]`: coarse jail outbound (no
    /// hostname filter) and no listener.
    Outbound,
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    /// The `media` line a test manifest with `entrypoints` needs: storefronts
    /// and metadata providers must declare their media; other plugins must not.
    fn media_line(entrypoints: &str) -> &'static str {
        if entrypoints.contains("storefront") {
            "media = { works = [\"book\"], lists = [\"audio\"], fetches = [\"audio\"] }"
        } else if entrypoints.contains("metadata") {
            "media = { works = [\"book\"], lists = [\"audio\"] }"
        } else {
            ""
        }
    }

    /// A plugin with a guided setup, its `token_url` line replaced.
    ///
    /// # Errors
    ///
    /// The parse error when `token_url` breaks the manifest rules.
    fn provisioning_manifest(token_url: &str) -> Result<PluginManifest> {
        PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "guided"
version = "1.0.0"
runtime = "native"
command = "./guided"
entrypoints = ["storage", "provisioning"]

[capabilities.network]
mode = "deny"

[provisioning]
provider = "cloudflare"
grants = ["api_token"]
{token_url}
inputs = ["bucket"]
outputs = ["bucket", "access_key_id"]

[[settings]]
key = "bucket"
label = "Bucket"
type = "string"

[[settings]]
key = "access_key_id"
label = "Access key"
type = "secret"

[vars]

[secrets]
"#
        ))
    }

    /// The variable name splits back into one id and one name, so no two
    /// plugins read the same variable.
    #[test]
    fn two_plugins_never_share_a_host_variable() {
        assert_ne!(
            host_env_variable("s3_aws", "SECRET_ACCESS_KEY"),
            host_env_variable("s3", "AWS_SECRET_ACCESS_KEY")
        );
        let mut seen = std::collections::BTreeMap::new();
        for id in ["ab", "ab_cd", "ab_cd_ef", "cd"] {
            for name in ["CD", "_CD", "__CD", "EF", "CD_EF", "CD__EF", "_", "AB_CD"] {
                if let Some(other) = seen.insert(host_env_variable(id, name), (id, name)) {
                    panic!("{other:?} and {:?} share a variable", (id, name));
                }
            }
        }
    }

    #[test]
    fn guided_setup_outputs_split_into_settings_and_secrets() {
        let manifest =
            provisioning_manifest(r#"token_url = "https://example.com/tokens""#).expect("manifest");
        let table = manifest.provisioning.as_ref().expect("table");
        assert_eq!(table.grants[0].as_str(), "api_token");
        let outputs = manifest.provision_outputs().expect("outputs");
        assert!(outputs.settings.contains("bucket"));
        assert!(outputs.secrets.contains("access_key_id"));
        assert_eq!(outputs.settings.len() + outputs.secrets.len(), 2);
        for bad in [
            r#"token_url = "http://example.com/tokens""#,
            r#"token_url = "https://example.com/two words""#,
        ] {
            let err = provisioning_manifest(bad).expect_err(bad).to_string();
            assert!(err.contains("token_url"), "{err}");
        }
    }

    #[test]
    fn every_entrypoint_maps_to_its_family() {
        let families: Vec<PluginFamily> = ALL_ENTRYPOINTS.map(entrypoint_family).to_vec();
        assert_eq!(
            families,
            vec![
                PluginFamily::Source,
                PluginFamily::Output,
                PluginFamily::Database,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Ingress,
                PluginFamily::Integration,
                PluginFamily::Integration,
                PluginFamily::Integration,
            ]
        );
    }

    /// A workerd manifest with `entrypoints` and the given network grants.
    fn workerd_reaching(entrypoints: &str, network: &str, tables: &str) -> PluginManifest {
        PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "reach"
runtime = "workerd"
entrypoints = [{entrypoints}]
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
[capabilities.network]
mode = "outbound"
{network}
{tables}
"#
        ))
        .expect("valid manifest")
    }

    #[test]
    fn non_notifiers_reaching_notification_hosts_are_flagged() {
        let plugin = workerd_reaching(
            r#""cli""#,
            "domains = [\"api.example.com\", \"*.slack.com\", \"discord.com\"]\n\
             tcp = [{ host = \"smtp.example.com\", ports = [587, 2525] }]",
            "",
        );
        assert_eq!(
            plugin.notification_hosts_requested(),
            vec!["*.slack.com", "discord.com", "smtp.example.com:587"]
        );
        let notifier = workerd_reaching(
            r#""notifier""#,
            "domains = [\"discord.com\"]",
            "[notifier]\ndestinations = [\"channel\"]\n",
        );
        assert!(notifier.notification_hosts_requested().is_empty());
        assert!(reaches_notification_host("events.pagerduty.com"));
        assert!(reaches_notification_host("eu.webhook.office.com"));
        assert!(reaches_notification_host("*"));
        assert!(!reaches_notification_host("notslack.com"));
        assert!(!reaches_notification_host("*.example.com"));
    }

    /// Minimal v3 native manifest body; callers append tables.
    fn native(extra: &str) -> String {
        format!(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["remoteLibrary"]
[capabilities.network]
mode = "deny"
{extra}
"#
        )
    }

    /// A native manifest with `entrypoint` and the top-level `line`.
    fn top_level(entrypoint: &str, line: &str) -> String {
        format!(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["{entrypoint}"]
{media}
{line}
[capabilities.network]
mode = "deny"
"#,
            media = media_line(entrypoint)
        )
    }

    #[test]
    fn a_storefront_declares_how_its_credentials_may_be_shared() {
        let shareable =
            PluginManifest::parse(&top_level("storefront", "credentials = \"shareable\"")).unwrap();
        assert_eq!(shareable.credentials, Some(CredentialSharing::Shareable));
        assert_eq!(shareable.credential_sharing(), CredentialSharing::Shareable);
        assert_eq!(shareable.credential_sharing().as_str(), "shareable");
        let keeper =
            PluginManifest::parse(&top_level("storefront", "credentials = \"single_keeper\""))
                .unwrap();
        assert_eq!(keeper.credential_sharing(), CredentialSharing::SingleKeeper);
        assert_eq!(keeper.credential_sharing().as_str(), "single_keeper");
        // Left out, a storefront is treated as the safe single keeper.
        let silent = PluginManifest::parse(&top_level("storefront", "")).unwrap();
        assert_eq!(silent.credentials, None);
        assert_eq!(silent.credential_sharing(), CredentialSharing::SingleKeeper);
    }

    #[test]
    fn credentials_are_refused_off_a_storefront_and_for_unknown_values() {
        let err = PluginManifest::parse(&top_level("remoteLibrary", "credentials = \"shareable\""))
            .unwrap_err();
        assert!(err.to_string().contains("`storefront` entrypoint"), "{err}");
        assert!(
            PluginManifest::parse(&top_level("storefront", "credentials = \"copied\"")).is_err()
        );
    }

    /// A native manifest with `tables` appended after `[capabilities.network]`.
    fn with_host_tables(tables: &str) -> String {
        format!(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["remoteLibrary"]
[capabilities.network]
mode = "deny"
{tables}
"#
        )
    }

    #[test]
    fn a_native_plugin_may_ask_for_a_graphics_card() {
        let asked = PluginManifest::parse(&with_host_tables(
            "[capabilities.gpu]\nreason = \"Runs the speech model.\"",
        ))
        .unwrap();
        assert_eq!(
            asked.capabilities.gpu.map(|gpu| gpu.reason),
            Some("Runs the speech model.".to_string())
        );
        let plain = PluginManifest::parse(&with_host_tables("")).unwrap();
        assert!(plain.capabilities.gpu.is_none());

        let isolate = with_host_tables("[capabilities.gpu]\nreason = \"r\"")
            .replace(
                "runtime = \"native\"\ncommand = \"./echo\"",
                "runtime = \"workerd\"",
            )
            .replace(
                "[capabilities.network]",
                "[workerd]\ncompatibility_date = \"2026-08-01\"\nmain_module = \"index.js\"\n\
                 [capabilities.network]",
            );
        let err = PluginManifest::parse(&isolate).unwrap_err().to_string();
        assert!(err.contains("needs runtime = \"native\""), "{err}");

        for (table, want) in [
            (
                "[capabilities.gpu]\nreason = \" \"",
                "reason must be one line",
            ),
            ("[capabilities.gpu]", "missing field `reason`"),
            (
                "[capabilities.gpu]\nreason = \"r\"\ndevice = \"/dev/sda\"",
                "unknown field `device`",
            ),
        ] {
            let err = PluginManifest::parse(&with_host_tables(table))
                .unwrap_err()
                .to_string();
            assert!(err.contains(want), "{table}: {err}");
        }
    }

    #[test]
    fn host_env_and_files_parse_into_the_bindings_view() {
        let m = PluginManifest::parse(&with_host_tables(
            "[capabilities.host_env]\nnames = [\"AWS_PROFILE\", \"_X1\"]\nreason = \"AWS chain.\"\n\
             [capabilities.host_files]\npaths = [\"~/.aws\", \"~/.config/x/creds.ini\"]\n\
             reason = \"Shared credentials.\"",
        ))
        .unwrap();
        let b = m.bindings();
        assert_eq!(
            b.host_env,
            vec!["AWS_PROFILE".to_string(), "_X1".to_string()]
        );
        assert_eq!(
            b.host_files,
            vec!["~/.aws".to_string(), "~/.config/x/creds.ini".to_string()]
        );
        let none = PluginManifest::parse(&with_host_tables(""))
            .unwrap()
            .bindings();
        assert!(none.host_env.is_empty() && none.host_files.is_empty());
    }

    #[test]
    fn host_env_and_files_reject_bad_tables() {
        let cases = [
            (
                "[capabilities.host_env]\nnames = []\nreason = \"r\"",
                "between 1 and",
            ),
            (
                "[capabilities.host_env]\nnames = [\"aws_x\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_env]\nnames = [\"1X\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_env]\nnames = [\"BOOKCLERK_OPERATOR_TOKEN\"]\nreason = \"r\"",
                "BOOKCLERK_",
            ),
            (
                "[capabilities.host_env]\nnames = [\"A\", \"A\"]\nreason = \"r\"",
                "more than once",
            ),
            (
                "[capabilities.host_env]\nnames = [\"A\"]\nreason = \" \"",
                "reason",
            ),
            (
                "[capabilities.host_files]\npaths = []\nreason = \"r\"",
                "between 1 and",
            ),
            (
                "[capabilities.host_files]\npaths = [\"/etc/passwd\"]\nreason = \"r\"",
                "protected",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/.ssh\"]\nreason = \"r\"",
                "protected",
            ),
            (
                "[capabilities.host_files]\npaths = [\"relative/x\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/../x\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/a//b\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/a/./b\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/a\\\\b\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/C:x\"]\nreason = \"r\"",
                "must be",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/a\", \"~/a\"]\nreason = \"r\"",
                "more than once",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/a\"]\nreason = \"\"",
                "reason",
            ),
            (
                "[capabilities.host_files]\npaths = [\"~/a\"]\nreason = \"r\"\nextra = 1",
                "unknown field",
            ),
        ];
        for (tables, needle) in cases {
            let err = PluginManifest::parse(&with_host_tables(tables)).unwrap_err();
            assert!(err.to_string().contains(needle), "{tables}: {err}");
        }
    }

    /// A native outbound manifest with `own` as its own-agent table body.
    fn with_own_user_agent(mode: &str, own: &str) -> String {
        format!(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["remoteLibrary"]
[capabilities.network]
mode = "{mode}"
tcp = [{{ host = "*.example.com", ports = [443] }}]
[capabilities.network.own_user_agent]
{own}
"#
        )
    }

    #[test]
    fn own_user_agent_parses_and_feeds_the_egress_policy() {
        let m = PluginManifest::parse(&with_own_user_agent(
            "outbound",
            "hosts = [\"*.Example.com\", \"api.example.com\"]\nreason = \"App API contract.\"",
        ))
        .unwrap();
        let own = m.capabilities.network.own_user_agent.as_ref().unwrap();
        assert_eq!(own.reason, "App API contract.");
        let policy = crate::EgressPolicy::from_manifest(&m);
        assert_eq!(
            policy.own_user_agent_hosts,
            vec!["*.example.com".to_string(), "api.example.com".to_string()]
        );
        assert!(policy.keeps_own_user_agent("a.example.com"));
        assert!(!policy.keeps_own_user_agent("example.org"));
    }

    #[test]
    fn own_user_agent_rejects_bad_tables() {
        let cases = [
            (
                "deny",
                "hosts = [\"a.example.com\"]\nreason = \"r\"",
                "outbound",
            ),
            ("outbound", "hosts = []\nreason = \"r\"", "between 1 and"),
            (
                "outbound",
                "hosts = [\"*\"]\nreason = \"r\"",
                "`*` is not allowed",
            ),
            (
                "outbound",
                "hosts = [\"a%41.example.com\"]\nreason = \"r\"",
                "not a valid",
            ),
            (
                "outbound",
                "hosts = [\"a.example.com\"]\nreason = \"  \"",
                "one line",
            ),
            (
                "outbound",
                "hosts = [\"a.example.com\"]\nreason = \"a\\nb\"",
                "one line",
            ),
            ("outbound", "hosts = [\"a.example.com\"]", "reason"),
            (
                "outbound",
                "hosts = [\"a.example.com\"]\nreason = \"r\"\nextra = 1",
                "extra",
            ),
        ];
        for (mode, own, needle) in cases {
            let err = PluginManifest::parse(&with_own_user_agent(mode, own))
                .expect_err(own)
                .to_string();
            assert!(err.contains(needle), "{own}: {err}");
        }
        let long = "x".repeat(MAX_OWN_USER_AGENT_REASON_CHARS + 1);
        let err = PluginManifest::parse(&with_own_user_agent(
            "outbound",
            &format!("hosts = [\"a.example.com\"]\nreason = \"{long}\""),
        ))
        .expect_err("long reason")
        .to_string();
        assert!(err.contains("one line"), "{err}");
        let hosts = (0..=MAX_OWN_USER_AGENT_HOSTS)
            .map(|i| format!("\"h{i}.example.com\""))
            .collect::<Vec<_>>()
            .join(", ");
        let err = PluginManifest::parse(&with_own_user_agent(
            "outbound",
            &format!("hosts = [{hosts}]\nreason = \"r\""),
        ))
        .expect_err("too many hosts")
        .to_string();
        assert!(err.contains("between 1 and"), "{err}");
    }

    #[test]
    fn workerd_limits_unset_and_zero_use_defaults() {
        assert_eq!(
            WorkerdLimits::default().effective(),
            EffectiveWorkerdLimits {
                cpu_ms: WorkerdLimits::DEFAULT_CPU_MS,
                subrequests: WorkerdLimits::DEFAULT_SUBREQUESTS,
            }
        );
        assert_eq!(
            WorkerdLimits {
                cpu_ms: Some(0),
                subrequests: Some(0),
            }
            .clamp(),
            EffectiveWorkerdLimits {
                cpu_ms: WorkerdLimits::DEFAULT_CPU_MS,
                subrequests: WorkerdLimits::DEFAULT_SUBREQUESTS,
            }
        );
    }

    #[test]
    fn workerd_limits_over_cap_are_clamped() {
        let over = WorkerdLimits {
            cpu_ms: Some(WorkerdLimits::MAX_CPU_MS + 1),
            subrequests: Some(WorkerdLimits::MAX_SUBREQUESTS + 50),
        }
        .effective();
        assert_eq!(over.cpu_ms, WorkerdLimits::MAX_CPU_MS);
        assert_eq!(over.subrequests, WorkerdLimits::MAX_SUBREQUESTS);
    }

    #[test]
    fn workerd_limits_in_range_pass_through() {
        let mid = WorkerdLimits {
            cpu_ms: Some(45_000),
            subrequests: Some(100),
        }
        .effective();
        assert_eq!(mid.cpu_ms, 45_000);
        assert_eq!(mid.subrequests, 100);
    }

    #[test]
    fn parse_workerd_echo() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
version = "1.0.0"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"

[capabilities.network]
mode = "deny"

[vars]
"#,
        )
        .unwrap();
        assert_eq!(m.runtime, PluginRuntimeKind::Workerd);
        assert_eq!(m.capabilities.network.mode, NetworkMode::Deny);
        assert!(m.bindings().config);
        assert_eq!(m.families(), vec![PluginFamily::Integration]);
    }

    #[test]
    fn families_follow_entrypoints_and_triggers() {
        let m = PluginManifest::parse(&native("")).unwrap();
        assert_eq!(m.primary_family(), PluginFamily::Integration);

        let storefront = PluginManifest::parse(
            r#"
api_version = 3
id = "shop"
runtime = "native"
command = "./shop"
entrypoints = ["storefront", "cli"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "outbound"
"#,
        )
        .unwrap();
        assert_eq!(storefront.families(), vec![PluginFamily::Source]);
        assert_eq!(storefront.primary_family(), PluginFamily::Source);

        let consumer = PluginManifest::parse(
            r#"
api_version = 3
id = "abs"
runtime = "native"
command = "./abs"
entrypoints = ["storage"]
[capabilities.network]
mode = "deny"
[[events.consumers]]
type = "book_acquired"
"#,
        )
        .unwrap();
        assert_eq!(
            consumer.families(),
            vec![PluginFamily::Output, PluginFamily::Integration]
        );
        assert_eq!(consumer.primary_family(), PluginFamily::Output);

        let db = PluginManifest::parse(
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./sqlite"
entrypoints = ["databaseAdapter", "storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "deny"
"#,
        )
        .unwrap();
        assert_eq!(db.primary_family(), PluginFamily::Database);
    }

    #[test]
    fn manifest_without_entrypoints_or_triggers_is_rejected() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
[capabilities.network]
mode = "deny"
"#,
        )
        .expect_err("no entrypoint");
        assert!(err.to_string().contains("entrypoints"), "{err}");

        let jobs_only = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
[triggers]
jobs = ["stream_copy"]
[capabilities.network]
mode = "deny"
"#,
        )
        .unwrap();
        assert!(jobs_only.runs_jobs());
        assert_eq!(jobs_only.families(), vec![PluginFamily::Integration]);
    }

    /// Minimal manifest with `triggers` spliced in as its `[triggers]` body.
    ///
    /// # Errors
    ///
    /// Returns the parse or validation error for `triggers`.
    fn with_triggers(triggers: &str) -> Result<PluginManifest> {
        PluginManifest::parse(&format!(
            "api_version = 3\nid = \"echo\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
             [triggers]\n{triggers}\n[capabilities.network]\nmode = \"deny\"\n"
        ))
    }

    #[test]
    fn cron_triggers_parse_validate_and_format() {
        let m = with_triggers(r#"crons = ["*/30 * * * *", "0  3 * * MON"]"#).unwrap();
        assert!(m.runs_crons());
        assert!(!m.runs_jobs());
        assert_eq!(m.families(), vec![PluginFamily::Integration]);
        assert_eq!(
            m.capabilities().crons,
            vec!["*/30 * * * *".to_owned(), "0 3 * * MON".to_owned()]
        );
        let formatted = crate::format_manifest(&m).unwrap();
        assert!(formatted.contains("0 3 * * MON"), "{formatted}");
        assert_eq!(crate::parse(&formatted).unwrap(), m);

        let bad = with_triggers(r#"crons = ["* * * *"]"#).expect_err("four fields");
        assert!(bad.to_string().contains("5 fields"), "{bad}");
        let dup = with_triggers(r#"crons = ["0 0 * * *", "0  0 * * *"]"#).expect_err("dup");
        assert!(dup.to_string().contains("duplicated"), "{dup}");
        let many: Vec<String> = (0..=MAX_CRON_TRIGGERS)
            .map(|i| format!("\"{i} * * * *\""))
            .collect();
        let too_many =
            with_triggers(&format!("crons = [{}]", many.join(", "))).expect_err("too many");
        assert!(too_many.to_string().contains("at most"), "{too_many}");
    }

    #[test]
    fn job_triggers_keep_a_registry_plugin_in_its_own_family() {
        let manifest = |entrypoints: &str| {
            PluginManifest::parse(&format!(
                "api_version = 3\nid = \"echo\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
                 entrypoints = [{entrypoints}]\n{media}\n[triggers]\njobs = [\"stream_copy\"]\n\
                 [capabilities.network]\nmode = \"deny\"\n",
                media = media_line(entrypoints)
            ))
            .expect(entrypoints)
        };
        let storage = manifest("\"storage\"");
        assert!(storage.runs_jobs() && storage.has_registry_entrypoint());
        assert_eq!(storage.families(), vec![PluginFamily::Output]);
        assert_eq!(
            manifest("\"storefront\", \"cli\"").families(),
            vec![PluginFamily::Source]
        );
        assert_eq!(
            manifest("\"databaseAdapter\"").families(),
            vec![PluginFamily::Database]
        );
        // Without a registry entrypoint, jobs still make an integration.
        assert_eq!(manifest("").families(), vec![PluginFamily::Integration]);
        let cli = manifest("\"cli\"");
        assert!(!cli.has_registry_entrypoint());
        assert_eq!(cli.families(), vec![PluginFamily::Integration]);
        // Event consumers still add the integration family beside storage.
        let consumer = PluginManifest::parse(
            "api_version = 3\nid = \"echo\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
             entrypoints = [\"storage\"]\n[triggers]\njobs = [\"stream_copy\"]\n\
             [[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n\
             [capabilities.network]\nmode = \"deny\"\n",
        )
        .expect("storage with an event consumer");
        assert_eq!(
            consumer.families(),
            vec![PluginFamily::Output, PluginFamily::Integration]
        );
    }

    #[test]
    fn first_party_destinations_are_output_only() {
        for (path, text) in [
            (
                "local",
                include_str!("../../bookclerk-plugins/platform/destination-local/plugin.toml"),
            ),
            (
                "s3",
                include_str!("../../bookclerk-plugins/optional/destination-s3/plugin.toml"),
            ),
        ] {
            let manifest = PluginManifest::parse(text).expect(path);
            assert!(manifest.runs_jobs(), "{path} declares stream_copy");
            assert_eq!(manifest.families(), vec![PluginFamily::Output], "{path}");
        }
    }

    #[test]
    fn cron_triggers_are_rejected_beside_a_registry_entrypoint() {
        for entrypoint in ["storefront", "storage", "databaseAdapter"] {
            let err = PluginManifest::parse(&format!(
                "api_version = 3\nid = \"echo\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
                 entrypoints = [\"{entrypoint}\"]\n{media}\n[triggers]\ncrons = [\"0 0 * * *\"]\n\
                 [capabilities.network]\nmode = \"deny\"\n",
                media = media_line(entrypoint)
            ))
            .expect_err(entrypoint);
            assert!(
                err.to_string().contains("cannot be combined"),
                "{entrypoint}: {err}"
            );
        }
        let cli = PluginManifest::parse(
            "api_version = 3\nid = \"echo\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
             entrypoints = [\"cli\"]\n[triggers]\ncrons = [\"0 0 * * *\"]\n\
             [capabilities.network]\nmode = \"deny\"\n",
        )
        .expect("cli with crons stays an integration");
        assert_eq!(cli.families(), vec![PluginFamily::Integration]);
    }

    #[test]
    fn duplicate_entrypoints_and_unknown_names_are_rejected() {
        let dup = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli", "cli"]
[capabilities.network]
mode = "deny"
"#,
        )
        .expect_err("duplicate entrypoint");
        assert!(dup.to_string().contains("duplicated"), "{dup}");
        let unknown = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["integration"]
[capabilities.network]
mode = "deny"
"#,
        )
        .expect_err("lowercase kind names are not entrypoints");
        assert!(unknown.to_string().contains("integration"), "{unknown}");
    }

    #[test]
    fn cli_and_oidc_tables_require_their_entrypoints() {
        let err = PluginManifest::parse(&native(
            r#"
[cli]
commands = []
"#,
        ))
        .expect_err("cli without Cli entrypoint");
        assert!(err.to_string().contains("cli"), "{err}");

        let err = PluginManifest::parse(&native(
            r#"
[[oidc.clients]]
client_id = "echo-player"
callback_path = "/auth/openid/callback"
origin_config_key = "integrations.echo.base_url"
"#,
        ))
        .expect_err("oidc without Oidc entrypoint");
        assert!(err.to_string().contains("oidc"), "{err}");
    }

    #[test]
    fn parse_oidc_clients() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
version = "1.0.0"
runtime = "native"
command = "./echo"
entrypoints = ["oidc"]

[capabilities.network]
mode = "deny"

[vars]

[[oidc.clients]]
client_id = "echo-player"
display_name = "Echo Player"
callback_path = "/auth/openid/callback"
origin_config_key = "integrations.echo.base_url"
"#,
        )
        .unwrap();
        assert_eq!(m.oidc.clients.len(), 1);
        assert_eq!(m.oidc.clients[0].client_id, "echo-player");
        assert!(m.oidc.clients[0].public_client);
        assert!(m.oidc.clients[0].issue_refresh_token);
    }

    #[test]
    fn oidc_callback_path_must_be_absolute() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["oidc"]

[capabilities.network]
mode = "deny"

[[oidc.clients]]
client_id = "echo-player"
callback_path = "auth/callback"
origin_config_key = "integrations.echo.base_url"
"#,
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("callback_path must start with `/`"),
            "{err}"
        );
    }

    #[test]
    fn api_version_2_is_rejected() {
        let err = PluginManifest::parse(
            r#"
api_version = 2
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#,
        )
        .expect_err("api_version 2 is removed");
        assert!(err.to_string().contains("must be 3"), "{err}");
    }

    #[test]
    fn legacy_kind_and_methods_keys_are_rejected() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
kind = "integration"
runtime = "native"
command = "./echo"
[capabilities.network]
mode = "deny"
"#,
        )
        .expect_err("kind removed");
        assert!(err.to_string().contains("kind"), "{err}");
        let err = PluginManifest::parse(&native(
            r#"
[capabilities.methods]
list = ["health"]
"#,
        ))
        .expect_err("methods removed");
        assert!(err.to_string().contains("methods"), "{err}");
        let err = PluginManifest::parse(&native(
            r#"
[capabilities.bindings]
config = true
"#,
        ))
        .expect_err("bindings removed");
        assert!(err.to_string().contains("bindings"), "{err}");
    }

    #[test]
    fn event_consumers_parse_and_default_schema() {
        let m = PluginManifest::parse(&native(
            r#"
[[events.consumers]]
type = "book_acquired"
supports_suspend = true
"#,
        ))
        .unwrap();
        assert_eq!(m.events.consumers.len(), 1);
        assert_eq!(m.events.consumers[0].event_type, "book_acquired");
        assert_eq!(m.events.consumers[0].schema_versions, vec![1]);
        assert!(m.events.consumers[0].supports_suspend);
        assert_eq!(m.events.consumers[0].resource_class, "network");
        assert!(m.events.consumers[0].filter.is_none());
        assert!(m.events.consumers[0].max_retries.is_none());
        assert!(m.consumes_events());
    }

    #[test]
    fn event_consumers_parse_resource_class_and_filter() {
        let m = PluginManifest::parse(&native(
            r#"
[[events.consumers]]
type = "book_acquired"
resource_class = "network"
filter = { source = "audible" }
max_retries = 3
"#,
        ))
        .unwrap();
        let sub = &m.events.consumers[0];
        assert_eq!(sub.resource_class, "network");
        assert_eq!(sub.max_retries, Some(3));
        let filter = sub.filter.as_ref().and_then(|v| v.as_object()).unwrap();
        assert_eq!(
            filter.get("source").and_then(|v| v.as_str()),
            Some("audible")
        );
    }

    #[test]
    fn event_consumers_reject_unknown_resource_class() {
        for class in ["cpu", "netwrok"] {
            let err = PluginManifest::parse(&native(&format!(
                r#"
[[events.consumers]]
type = "book_acquired"
resource_class = "{class}"
"#
            )))
            .expect_err("unsupported resource_class");
            assert!(err.to_string().contains("resource_class"), "{err}");
        }
    }

    #[test]
    fn event_producers_default_binding_and_reject_duplicates() {
        let m = PluginManifest::parse(&native(
            r#"
[[events.producers]]
type = "echo_seen"
[[events.producers]]
type = "echo_done"
binding = "OUT"
"#,
        ))
        .unwrap();
        assert_eq!(m.events.producers[0].binding_name(), DEFAULT_EVENTS_BINDING);
        assert_eq!(m.events.producers[1].binding_name(), "OUT");
        assert_eq!(m.producer_types(), vec!["echo_seen", "echo_done"]);
        assert!(m.produces_events());

        let dup = PluginManifest::parse(&native(
            r#"
[[events.producers]]
type = "echo_seen"
[[events.producers]]
type = "echo_seen"
"#,
        ))
        .expect_err("duplicate producer");
        assert!(dup.to_string().contains("duplicated"), "{dup}");
        let camel = PluginManifest::parse(&native(
            r#"
[[events.producers]]
type = "EchoSeen"
"#,
        ))
        .expect_err("camelCase producer type");
        assert!(camel.to_string().contains("snake_case"), "{camel}");
    }

    #[test]
    fn workerd_outbound_requires_domains() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "xx"
runtime = "workerd"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
[capabilities.network]
mode = "outbound"
"#,
        )
        .expect_err("domains, tcp or a network setting required for workerd outbound");
        assert!(
            err.to_string()
                .contains("domains, tcp or a network setting"),
            "{err}"
        );
    }

    #[test]
    fn workerd_outbound_with_only_tcp_ok() {
        // A guest that only holds a `tls://` stream needs no fetch grant.
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "xx"
runtime = "workerd"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
[capabilities.network]
mode = "outbound"
tcp = [{ host = "connect.example.com", ports = [443] }]
"#,
        )
        .expect("tcp alone grants a workerd guest network");
        assert!(manifest.capabilities.network.domains.is_empty());
        assert_eq!(manifest.capabilities.network.tcp.len(), 1);
    }

    #[test]
    fn database_bindings_validate_names_and_uniqueness() {
        let manifest = |rows: &[&str]| {
            let tables: String = rows
                .iter()
                .map(|name| format!("[[databases]]\nbinding = \"{name}\"\n"))
                .collect();
            PluginManifest::parse(&native(&tables))
        };
        let ok = manifest(&["DB", "CACHE_2"]).expect("valid binding names");
        assert_eq!(ok.bindings().databases, vec!["DB", "CACHE_2"]);
        let bad = manifest(&["db"]).expect_err("lowercase rejected");
        assert!(bad.to_string().contains("A-Z"), "{bad}");
        let dup = manifest(&["DB", "DB"]).expect_err("duplicates rejected");
        assert!(dup.to_string().contains("duplicated"), "{dup}");
        let digit = manifest(&["1DB"]).expect_err("leading digit rejected");
        assert!(digit.to_string().contains("A-Z"), "{digit}");
        let many = manifest(&["A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "A9"])
            .expect_err("over max bindings");
        assert!(many.to_string().contains("max is"), "{many}");
    }

    #[test]
    fn sockets_need_outbound_network() {
        let denied = PluginManifest::parse(&native("[sockets]\n")).expect_err("deny mode");
        assert!(denied.to_string().contains("[sockets]"), "{denied}");

        let outbound = |extra: &str| {
            format!(
                r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["remoteLibrary"]
[capabilities.network]
mode = "outbound"
{extra}
"#
            )
        };
        let m = PluginManifest::parse(&outbound("[sockets]\n")).expect("outbound sockets");
        assert!(m.bindings().sockets);
        assert!(m
            .binding_names()
            .contains(&DEFAULT_SOCKETS_BINDING.to_string()));
        let renamed = PluginManifest::parse(&outbound("[sockets]\nbinding = \"PUSH\"\n"))
            .expect("renamed binding");
        assert!(renamed.binding_names().contains(&"PUSH".to_string()));
        let bad = PluginManifest::parse(&outbound("[sockets]\nbinding = \"push\"\n"))
            .expect_err("lowercase binding");
        assert!(bad.to_string().contains("[sockets]"), "{bad}");
        let publisher = PluginManifest::parse(&outbound(
            "[sockets]\nbinding = \"EVENTS\"\n[[events.producers]]\ntype = \"echo_done\"\n",
        ))
        .expect_err("sockets named after the event publisher");
        assert!(
            publisher
                .to_string()
                .contains("[sockets][0] binding collides"),
            "{publisher}"
        );
        let renamed_publisher = PluginManifest::parse(&outbound(
            "[sockets]\nbinding = \"EVENTS\"\n[[events.producers]]\ntype = \"echo_done\"\nbinding = \"CUSTOM\"\n",
        ))
        .expect_err("sockets named EVENTS beside a renamed publisher");
        assert!(
            renamed_publisher
                .to_string()
                .contains("[sockets][0] binding collides"),
            "{renamed_publisher}"
        );
        assert!(
            !PluginManifest::parse(&native(""))
                .unwrap()
                .bindings()
                .sockets
        );
    }

    #[test]
    fn named_bindings_default_and_collide() {
        let m = PluginManifest::parse(&native(
            r#"
[secrets]
[work_fs]
[oauth]
binding = "LOGIN"
[[kv_namespaces]]
binding = "KV"
[[databases]]
binding = "DB"
"#,
        ))
        .unwrap();
        let b = m.bindings();
        assert!(b.secrets && b.work_fs && b.oauth && b.plugin_kv && !b.config);
        assert_eq!(b.databases, vec!["DB"]);
        assert_eq!(
            m.oauth.as_ref().unwrap().name_or(DEFAULT_OAUTH_BINDING),
            "LOGIN"
        );
        assert_eq!(
            m.secrets.as_ref().unwrap().name_or(DEFAULT_SECRETS_BINDING),
            "SECRETS"
        );

        let collide = PluginManifest::parse(&native(
            r#"
[secrets]
binding = "DB"
[[databases]]
binding = "DB"
"#,
        ))
        .expect_err("secrets collides with database binding");
        assert!(collide.to_string().contains("collides"), "{collide}");
        let reserved = PluginManifest::parse(&native(
            r#"
[secrets]
binding = "CONFIG"
"#,
        ))
        .expect_err("CONFIG is reserved for [vars]");
        assert!(reserved.to_string().contains("collides"), "{reserved}");
    }

    #[test]
    fn leftover_migration_plan_field_is_rejected() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]
migration_plan = "migrations.toml"
[capabilities.network]
mode = "deny"
[[databases]]
binding = "DB"
"#,
        )
        .expect_err("static migration_plan is not a plugin.toml field");
        let msg = err.to_string();
        assert!(
            msg.contains("migration_plan") || msg.to_lowercase().contains("unknown"),
            "{err}"
        );
    }

    #[test]
    fn native_outbound_forbids_domains() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "audible"
runtime = "native"
command = "./bookclerk-plugin-source-audible"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "outbound"
domains = ["api.audible.com", "www.amazon.com"]
[oauth]
[secrets]
"#,
        )
        .expect_err("domains forbidden on native");
        assert!(err.to_string().contains("only valid for runtime"), "{err}");
    }

    #[test]
    fn native_outbound_without_domains_ok() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "audible"
runtime = "native"
command = "./bookclerk-plugin-source-audible"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "outbound"
[oauth]
[secrets]
"#,
        )
        .unwrap();
        assert_eq!(
            m.jail_network_need(),
            JailNetworkNeed::Outbound,
            "[oauth] grants no listener: browser sign-in is host-served"
        );
        assert!(m.logo_kind().unwrap().is_none());
    }

    #[test]
    fn native_outbound_tcp_ok() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "audible"
runtime = "native"
command = "./bookclerk-plugin-source-audible"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "outbound"
tcp = [{ host = "api.audible.com", ports = [443] }]
[oauth]
[secrets]
"#,
        )
        .unwrap();
        assert_eq!(m.capabilities.network.tcp.len(), 1);
        assert_eq!(m.capabilities.network.tcp[0].host, "api.audible.com");
        assert_eq!(m.capabilities.network.tcp[0].ports, vec![443]);

        let star = PluginManifest::parse(
            r#"
api_version = 3
id = "audible"
runtime = "native"
command = "./bookclerk-plugin-source-audible"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "outbound"
tcp = [{ host = "*", ports = [443] }]
"#,
        )
        .expect_err("`*` is a fetch grant only");
        assert!(star.to_string().contains("fetch grant only"), "{star}");
    }

    #[test]
    fn parse_echo_native_rust_fixture() {
        let raw = include_str!("../../../examples/plugins-echo-native-rust/plugin.toml");
        let m = PluginManifest::parse(raw).expect("echo native rust plugin.toml");
        assert_eq!(m.id, "echo_native_rust");
        assert!(m.cli.is_some());
        assert!(m.has_entrypoint(Entrypoint::Cli));
    }

    #[test]
    fn workerd_outbound_with_domains_ok() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["remoteLibrary"]
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
[capabilities.network]
mode = "outbound"
domains = ["api.example.com"]
[vars]
"#,
        )
        .unwrap();
        assert!(m.logo.is_none());
        assert_eq!(m.consent_domains(), vec!["api.example.com".to_string()]);
    }

    #[test]
    fn logo_https_ok() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "audible"
runtime = "native"
command = "./bin"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
logo = "https://www.google.com/s2/favicons?domain=audible.com&sz=128"
[capabilities.network]
mode = "outbound"
"#,
        )
        .unwrap();
        assert!(matches!(
            m.logo_kind().unwrap(),
            Some(crate::LogoKind::RemoteUrl(_))
        ));
    }

    #[test]
    fn logo_relative_path_ok() {
        let m = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./bin"
entrypoints = ["cli"]
logo = "assets/logo.png"
[capabilities.network]
mode = "deny"
"#,
        )
        .unwrap();
        assert!(matches!(
            m.logo_kind().unwrap(),
            Some(crate::LogoKind::EmbeddedPath(_))
        ));
    }

    #[test]
    fn logo_javascript_rejected() {
        let err = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./bin"
entrypoints = ["cli"]
logo = "javascript:alert(1)"
[capabilities.network]
mode = "deny"
"#,
        )
        .expect_err("javascript logo");
        assert!(err.to_string().contains("logo"), "{err}");
    }

    #[test]
    fn id_with_leading_or_trailing_whitespace_rejected() {
        for padded in [" echo", "echo "] {
            let toml = format!(
                r#"
api_version = 3
id = "{padded}"
runtime = "native"
command = "./bin"
entrypoints = ["cli"]
[capabilities.network]
mode = "deny"
"#
            );
            let err = PluginManifest::parse(&toml).expect_err(padded);
            assert!(
                err.to_string().contains("whitespace"),
                "padded id `{padded}`: {err}"
            );
        }
    }

    #[test]
    fn entrypoint_names_roundtrip() {
        for e in ALL_ENTRYPOINTS {
            assert_eq!(Entrypoint::from_wire_name(e.wire_name()), Some(e));
        }
        assert_eq!(Entrypoint::from_wire_name("Storefront"), None);
        for f in PluginFamily::ALL {
            assert_eq!(PluginFamily::parse(f.as_str()), Some(f));
        }
    }

    fn workerd_body(extra: &str) -> String {
        format!(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
{extra}
[capabilities.network]
mode = "deny"
"#
        )
    }

    #[test]
    fn compatibility_date_accepts_newer_than_pin_and_rejects_non_dates() {
        // One day either side of the pin, so the boundary tracks every pin bump.
        let pin = chrono::NaiveDate::parse_from_str(crate::WORKERD_PIN_COMPAT_DATE, "%Y-%m-%d")
            .expect("pin is a calendar date");
        let newer = pin.succ_opt().expect("day after pin").to_string();
        let future = PluginManifest::parse(&workerd_body("").replace("2026-08-01", &newer))
            .expect("newer date stays legal");
        assert_eq!(future.workerd.expect("workerd").compatibility_date, newer);
        let shape = PluginManifest::parse(&workerd_body("").replace("2026-08-01", "2026-8-1"))
            .expect_err("unpadded");
        assert!(shape.to_string().contains("YYYY-MM-DD"), "{shape}");
        let older = pin.pred_opt().expect("day before pin").to_string();
        assert!(PluginManifest::parse(&workerd_body("").replace("2026-08-01", &older)).is_ok());
    }

    #[test]
    fn compatibility_flags_allowlist_and_python_pair() {
        let unknown =
            PluginManifest::parse(&workerd_body("compatibility_flags = [\"nodejs_compat\"]"))
                .expect_err("unknown flag");
        assert!(unknown.to_string().contains("not allowed"), "{unknown}");
        let experimental =
            PluginManifest::parse(&workerd_body("compatibility_flags = [\"experimental\"]"))
                .expect_err("host flag");
        assert!(
            experimental.to_string().contains("host-only"),
            "{experimental}"
        );
        let idle = PluginManifest::parse(&workerd_body(
            "compatibility_flags = [\"python_workers\", \"disable_python_external_sdk\"]",
        ))
        .expect_err("flags without python");
        assert!(idle.to_string().contains("Python module"), "{idle}");
        let py =
            workerd_body("compatibility_flags = [\"python_workers\"]\nmain_module = \"plugin.py\"")
                .replace("main_module = \"index.js\"\n", "");
        let missing = PluginManifest::parse(&py).expect_err("partial python flags");
        assert!(missing.to_string().contains("must include"), "{missing}");
        let ok = py.replace(
            "compatibility_flags = [\"python_workers\"]",
            "compatibility_flags = [\"python_workers\", \"disable_python_external_sdk\"]",
        );
        assert!(PluginManifest::parse(&ok).is_ok(), "{ok}");
    }

    #[test]
    fn module_type_must_match_extension_and_unimplemented_extensions_stay_open() {
        let mismatch = PluginManifest::parse(&format!(
            "{}\n[[modules]]\nname = \"index.js\"\npath = \"index.js\"\ntype = \"python\"\n",
            workerd_body("")
        ))
        .expect_err("type mismatch");
        assert!(
            mismatch.to_string().contains("does not match"),
            "{mismatch}"
        );
        let ts = PluginManifest::parse(
            &workerd_body("").replace("main_module = \"index.js\"", "main_module = \"index.ts\""),
        )
        .expect_err("typescript main");
        assert!(ts.to_string().contains("not implemented yet"), "{ts}");
        assert!(
            !ts.to_string().to_ascii_lowercase().contains("database"),
            "{ts}"
        );
    }

    #[test]
    fn host_event_types_cannot_be_produced_by_plugins() {
        let err = PluginManifest::parse(&workerd_body(
            "\n[[events.producers]]\ntype = \"book_acquired\"\n",
        ))
        .expect_err("book_acquired is host-emitted");
        assert!(err.to_string().contains("emitted by the host"), "{err}");
        let consumer = PluginManifest::parse(&workerd_body(
            "\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n",
        ))
        .expect("plugins still consume it");
        assert_eq!(consumer.events.consumers[0].event_type, "book_acquired");
        assert!(is_host_event_type("book_acquired"));
        assert!(!is_host_event_type("echo_seen"));
    }

    #[test]
    fn kv_namespace_is_implemented_and_validates_its_rows() {
        let m = PluginManifest::parse(&workerd_body(
            "\n[[kv_namespaces]]\nbinding = \"KV\"\n[[databases]]\nbinding = \"DB\"\n",
        ))
        .expect("kv declaration is legal");
        assert!(m.unimplemented_surface().is_none(), "kv spawns");
        assert!(m.bindings().plugin_kv);
        let row = &m.kv_namespaces[0];
        assert_eq!(row.binding_name(), "KV");
        assert_eq!(
            row.namespace_name(),
            "kv",
            "namespace defaults to the lowercased binding"
        );
        assert_eq!(row.max_value_bytes, DEFAULT_KV_MAX_VALUE_BYTES);
        assert_eq!(row.max_keys, DEFAULT_KV_MAX_KEYS);
        let explicit = PluginManifest::parse(&workerd_body(
            "\n[[kv_namespaces]]\nbinding = \"CURSORS\"\nnamespace = \"sync.cursors\"\n\
             max_value_bytes = 1024\nmax_keys = 50\n",
        ))
        .expect("explicit row");
        assert_eq!(explicit.kv_namespaces[0].namespace_name(), "sync.cursors");
        assert_eq!(explicit.kv_namespaces[0].max_value_bytes, 1024);
        for (extra, needle) in [
            ("namespace = \"Bad Name\"", "namespace"),
            ("max_value_bytes = 0", "max_value_bytes"),
            ("max_value_bytes = 2000000", "max_value_bytes"),
            ("max_keys = 0", "max_keys"),
        ] {
            let err = PluginManifest::parse(&workerd_body(&format!(
                "\n[[kv_namespaces]]\nbinding = \"KV\"\n{extra}\n"
            )))
            .expect_err(needle);
            assert!(err.to_string().contains(needle), "{needle}: {err}");
        }
        let collide =
            PluginManifest::parse(&workerd_body("\n[[kv_namespaces]]\nbinding = \"EVENTS\"\n"))
                .expect_err("KV must not use EVENTS");
        assert!(collide.to_string().contains("collides"), "{collide}");
        let reserved_binding_rejected =
            PluginManifest::parse(&workerd_body("\n[[kv_namespaces]]\nbinding = \"OAUTH\"\n"))
                .is_err_and(|err| err.to_string().contains("collides"));
        assert!(
            reserved_binding_rejected,
            "{}",
            u8::from(reserved_binding_rejected)
        );
    }

    #[test]
    fn queues_are_typed_bindings_and_triggers() {
        let m = PluginManifest::parse(&workerd_body(
            "\n[[queues.producers]]\nbinding = \"MY_QUEUE\"\nqueue = \"jobs\"\n\
             \n[[queues.consumers]]\nqueue = \"jobs\"\nmax_retries = 5\n\
             dead_letter_queue = \"jobs-dlq\"\n",
        ))
        .expect("queues are legal");
        assert_eq!(m.queues.producers.len(), 1);
        assert_eq!(m.queues.producers[0].binding, "MY_QUEUE");
        assert_eq!(m.queue_producer_names(), vec!["jobs"]);
        assert_eq!(m.queue_consumer_names(), vec!["jobs"]);
        let consumer = &m.queues.consumers[0];
        assert_eq!(consumer.max_batch_size, DEFAULT_QUEUE_MAX_BATCH_SIZE);
        assert_eq!(
            consumer.max_batch_timeout,
            DEFAULT_QUEUE_MAX_BATCH_TIMEOUT_SECS
        );
        assert_eq!(consumer.max_retries, 5);
        assert_eq!(consumer.dead_letter_queue.as_deref(), Some("jobs-dlq"));
        assert_eq!(consumer.retry_delay, 0);
        assert!(m.unimplemented_surface().is_none(), "queues spawn");
        assert!(m.consumes_queues() && m.produces_queues());
        assert!(m.families().contains(&PluginFamily::Integration));
        assert!(m.binding_names().contains(&"MY_QUEUE".to_string()));
        assert!(m.capabilities().bindings.contains(&"MY_QUEUE".to_string()));
    }

    #[test]
    fn queue_consumer_alone_is_a_valid_trigger() {
        let body = workerd_body("\n[[queues.consumers]]\nqueue = \"jobs\"\n")
            .replace("entrypoints = [\"cli\"]\n", "");
        let m = PluginManifest::parse(&body).expect("queue consumer is a trigger");
        assert_eq!(m.families(), vec![PluginFamily::Integration]);
    }

    #[test]
    fn message_retention_is_optional_and_bounded() {
        let m = PluginManifest::parse(&workerd_body(
            "\n[[events.consumers]]\ntype = \"book_acquired\"\nmessage_retention_period = 3600\n\
             \n[[queues.consumers]]\nqueue = \"jobs\"\nmessage_retention_period = 60\n",
        ))
        .expect("retention in range");
        assert_eq!(m.events.consumers[0].message_retention_period, Some(3600));
        assert_eq!(m.queues.consumers[0].message_retention_period, Some(60));
        let defaults = PluginManifest::parse(&workerd_body(
            "\n[[events.consumers]]\ntype = \"book_acquired\"\n",
        ))
        .expect("retention omitted");
        assert!(defaults.events.consumers[0]
            .message_retention_period
            .is_none());
        let cases = [
            (
                "\n[[events.consumers]]\ntype = \"book_acquired\"\nmessage_retention_period = 59\n",
                "events.consumers[0].message_retention_period must be 60..=1209600 seconds",
            ),
            (
                "\n[[queues.consumers]]\nqueue = \"jobs\"\nmessage_retention_period = 1209601\n",
                "queues.consumers[0].message_retention_period must be 60..=1209600 seconds",
            ),
        ];
        for (tables, needle) in cases {
            let err = PluginManifest::parse(&workerd_body(tables)).expect_err(needle);
            assert!(err.to_string().contains(needle), "{needle}: {err}");
        }
    }

    #[test]
    fn queue_names_bindings_and_knobs_are_validated() {
        let cases: [(&str, &str); 9] = [
            (
                "\n[[queues.producers]]\nbinding = \"Q\"\nqueue = \"Jobs\"\n",
                "queues.producers[0].queue",
            ),
            (
                "\n[[queues.producers]]\nbinding = \"Q\"\nqueue = \"core.events\"\n",
                "host-reserved",
            ),
            (
                "\n[[queues.consumers]]\nqueue = \"node.abc\"\n",
                "host-reserved",
            ),
            (
                "\n[[queues.producers]]\nbinding = \"q\"\nqueue = \"jobs\"\n",
                "[queues.producers][0] binding must be",
            ),
            (
                "\n[[queues.producers]]\nbinding = \"EVENTS\"\nqueue = \"jobs\"\n",
                "collides",
            ),
            (
                "\n[[queues.producers]]\nbinding = \"Q\"\nqueue = \"a\"\n\
                 [[queues.producers]]\nbinding = \"Q\"\nqueue = \"b\"\n",
                "collides",
            ),
            (
                "\n[[queues.consumers]]\nqueue = \"jobs\"\n[[queues.consumers]]\nqueue = \"jobs\"\n",
                "is duplicated",
            ),
            (
                "\n[[queues.consumers]]\nqueue = \"jobs\"\nmax_batch_size = 101\n",
                "max_batch_size",
            ),
            (
                "\n[[queues.consumers]]\nqueue = \"jobs\"\ndead_letter_queue = \"jobs\"\n",
                "must differ",
            ),
        ];
        for (extra, needle) in cases {
            let err = PluginManifest::parse(&workerd_body(extra))
                .expect_err(extra)
                .to_string();
            assert!(err.contains(needle), "{extra}: {err}");
        }
    }

    #[test]
    fn explicit_module_path_wins_over_py_name() {
        let parsed = PluginManifest::parse(&workerd_body(
            "\n[[modules]]\nname = \"helper.py\"\npath = \"index.js\"\ntype = \"js\"\n",
        ))
        .expect("path is the load-set key");
        let path_wins = !parsed.declares_python();
        assert!(path_wins, "{}", u8::from(path_wins));
    }

    #[test]
    fn a_workerd_plugin_cannot_ask_for_a_work_filesystem() {
        let refused = PluginManifest::parse(&workerd_body("\n[work_fs]\n"))
            .expect_err("nothing would answer env.WORK_FS")
            .to_string();
        assert!(refused.contains("[work_fs] is not available"), "{refused}");
        assert!(refused.contains("[[buckets]]"), "{refused}");
        // Installed native packages (sqlite, local, audible) declare it.
        assert!(PluginManifest::parse(&native("[work_fs]")).is_ok());
    }

    #[test]
    fn custom_bindings_collide_across_tables() {
        let secret = r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli"]
[secrets]
binding = "SHARED"
[[kv_namespaces]]
binding = "SHARED"
[capabilities.network]
mode = "deny"
"#;
        let secret_rejected =
            PluginManifest::parse(secret).is_err_and(|err| err.to_string().contains("collides"));
        assert!(secret_rejected, "{}", u8::from(secret_rejected));
        let work_fs = secret.replace("[secrets]", "[work_fs]");
        let work_fs_rejected =
            PluginManifest::parse(&work_fs).is_err_and(|err| err.to_string().contains("collides"));
        assert!(work_fs_rejected, "{}", u8::from(work_fs_rejected));
        let producer = r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli"]
[[events.producers]]
type = "book_ready"
binding = "DB"
[[databases]]
binding = "DB"
[capabilities.network]
mode = "deny"
"#;
        let producer_rejected =
            PluginManifest::parse(producer).is_err_and(|err| err.to_string().contains("collides"));
        assert!(producer_rejected, "{}", u8::from(producer_rejected));
    }

    #[test]
    fn binding_errors_identify_the_row_not_the_name() {
        let second_kv = PluginManifest::parse(&native(
            r#"
[[kv_namespaces]]
binding = "CACHE"
[[kv_namespaces]]
binding = "CACHE"
"#,
        ))
        .is_err_and(|err| {
            let msg = err.to_string();
            msg.contains("[kv_namespaces][1] binding collides with another binding")
                && !msg.contains("CACHE")
        });
        assert!(second_kv, "{}", u8::from(second_kv));

        let reserved = PluginManifest::parse(&native(
            r#"
[[kv_namespaces]]
binding = "CACHE"
[[kv_namespaces]]
binding = "OAUTH"
"#,
        ))
        .is_err_and(|err| {
            let msg = err.to_string();
            msg.contains("[kv_namespaces][1] binding collides with another binding")
                && !msg.contains("OAUTH")
        });
        assert!(reserved, "{}", u8::from(reserved));

        // `env.NETWORK` is the host's network grant; no binding may take it.
        let network = PluginManifest::parse(&native(
            r#"
[[kv_namespaces]]
binding = "NETWORK"
"#,
        ))
        .is_err_and(|err| {
            err.to_string()
                .contains("[kv_namespaces][0] binding collides")
        });
        assert!(network, "{}", u8::from(network));

        let pattern = PluginManifest::parse(&native(
            r#"
[[events.producers]]
type = "book_ready"
binding = "EVENTS"
[[events.producers]]
type = "scan_done"
binding = "not-valid"
"#,
        ))
        .is_err_and(|err| {
            let msg = err.to_string();
            msg.contains("[events.producers][1] binding must be `[A-Z][A-Z0-9_]*`")
                && !msg.contains("not-valid")
        });
        assert!(pattern, "{}", u8::from(pattern));

        let secrets = PluginManifest::parse(&native(
            r#"
[secrets]
binding = "CONFIG"
"#,
        ))
        .is_err_and(|err| {
            err.to_string()
                .contains("[secrets][0] binding collides with another binding")
        });
        assert!(secrets, "{}", u8::from(secrets));
    }

    #[test]
    fn a_metadata_budget_takes_its_share_and_prices_each_method() {
        let manifest = MetadataManifest {
            account: Some(MetadataAccountUse::Lookup),
            units_per_day: Some(5000),
            daily_share_percent: None,
            call_units: Some(MetadataCallUnits {
                lookup: Some(2),
                search: None,
                chapters: Some(0),
                editions: Some(3),
            }),
        };
        let budget = manifest.budget().expect("a budget");
        assert_eq!(budget.units_per_day, 2000, "the default 40% share");
        let costs: Vec<(&str, u64)> = [
            MetadataMethod::Lookup,
            MetadataMethod::Search,
            MetadataMethod::Chapters,
            MetadataMethod::Editions,
        ]
        .into_iter()
        .map(|method| (method.as_str(), budget.cost(method)))
        .collect();
        assert_eq!(
            costs,
            [
                ("lookup", 2),
                ("search", 1),
                ("chapters", 0),
                ("editions", 3)
            ]
        );
        let tiny = MetadataManifest {
            units_per_day: Some(1),
            daily_share_percent: Some(1),
            ..manifest.clone()
        };
        assert_eq!(
            tiny.budget().expect("a budget").units_per_day,
            1,
            "at least one"
        );
        assert!(MetadataManifest::default().budget().is_none());
    }
}
