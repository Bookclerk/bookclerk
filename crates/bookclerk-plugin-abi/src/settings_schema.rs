//! Operator-facing plugin settings schema (`[[settings]]` in `plugin.toml`).
//!
//! A plugin declares the keys an operator may set on one of its instances,
//! their types, and their defaults. The host validates instance documents
//! against this schema and renders it in Settings; it hard-codes nothing per
//! plugin. The same struct is the `plugin.toml` TOML shape and the JSON body
//! pinned in the library database at enrollment.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::generated::{ConfigOption, ConfigOptionValue};

/// Schema revision of [`SettingsSchema`] as pinned in the database.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Maximum `[[settings]]` entries one manifest may declare.
pub const MAX_SETTINGS: usize = 32;

/// Maximum enum values one setting may declare.
pub const MAX_SETTING_VALUES: usize = 64;

/// Maximum UTF-8 size of one string setting value.
pub const MAX_SETTING_STRING_BYTES: usize = 1024;

/// Maximum columns one [`SettingKind::Table`] setting may declare.
pub const MAX_TABLE_COLUMNS: usize = 16;

/// Maximum rows one [`SettingKind::Table`] value may hold.
pub const MAX_TABLE_ROWS: usize = 64;

/// Random bytes in a secret the library makes ([`SettingSpec::generated`]):
/// as many as an Ed25519 or HMAC-SHA-256 key takes. The plugin gets them as
/// 43 characters of base64url without padding.
pub const GENERATED_SECRET_BYTES: usize = 32;

/// Value type of one setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    /// Free-form UTF-8 string (at most [`MAX_SETTING_STRING_BYTES`]).
    String,
    /// Boolean.
    Bool,
    /// Signed 64-bit integer.
    Integer,
    /// One of the declared [`SettingSpec::values`] ids.
    Enum,
    /// Sealed secret: delivered in `SECRETS`, never stored in a document.
    Secret,
    /// Rows of records: a JSON array of objects whose keys are the declared
    /// [`SettingSpec::columns`] (at most [`MAX_TABLE_ROWS`] rows). A row may
    /// leave out a column that is not required, so adding a column keeps
    /// existing rows valid.
    Table,
    /// One of this plugin's connected accounts, by account id (the
    /// `accounts` row of the plugin's PluginKey); empty when none is
    /// chosen. Settings offers the
    /// accounts that exist; the host hands the chosen account's sealed
    /// credential to the calls that act as it (a metadata provider whose
    /// manifest declares `[metadata] account = "lookup"`), and the guest
    /// receives only the id in `CONFIG`.
    Account,
}

impl SettingKind {
    /// Wire / UI name (`string`, `bool`, `integer`, `enum`, `secret`,
    /// `table`, `account`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Bool => "bool",
            Self::Integer => "integer",
            Self::Enum => "enum",
            Self::Secret => "secret",
            Self::Table => "table",
            Self::Account => "account",
        }
    }

    /// True for the kinds a table column may have: string, bool, integer
    /// and enum.
    #[must_use]
    pub fn is_scalar(self) -> bool {
        match self {
            Self::String | Self::Bool | Self::Integer | Self::Enum => true,
            Self::Secret | Self::Table | Self::Account => false,
        }
    }
}

/// How a string setting's value names a network destination
/// (`network` in `[[settings]]`).
///
/// A setting that declares one may widen the plugin's network grant: the host
/// derives the destination from the value an operator saves and lists it on
/// the consent form, and the plugin reaches it only once it is approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingNetwork {
    /// An HTTP(S) URL the plugin fetches (`https://abs.home.lan:13378`). A
    /// bare `host[:port]` means `https://`. Grants a fetch to that host and
    /// port.
    Fetch,
    /// A `host:port` the plugin opens a raw TCP socket to
    /// (`db.home.lan:5432`); a bare host takes
    /// [`SettingSpec::default_port`]. Grants TCP to that host and port.
    Tcp,
}

impl SettingNetwork {
    /// Wire / manifest name (`fetch`, `tcp`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Tcp => "tcp",
        }
    }
}

/// One selectable value of an [`SettingKind::Enum`] setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingValueSpec {
    /// Stored value.
    pub id: String,
    /// Operator-facing label; defaults to `id`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// One `[[settings]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingSpec {
    /// Setting key (`^[a-z][a-z0-9_]{0,63}$`), unique within the plugin.
    pub key: String,
    /// Operator-facing label; defaults to `key`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Value type.
    #[serde(rename = "type")]
    pub kind: SettingKind,
    /// Allowed values for [`SettingKind::Enum`]; empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<SettingValueSpec>,
    /// Default applied when the instance document omits the key. Not allowed
    /// for secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// When true, a spawn without a value (document or default) fails.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Optional help text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Columns of a [`SettingKind::Table`] setting, in display order; empty
    /// otherwise. Each column is a scalar entry: its `key` names the record
    /// field, `required` means every row must have a value (from the row or
    /// the column `default`), and it declares no columns of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<SettingSpec>,
    /// Whether the value names a network destination the plugin may reach
    /// once the operator approves it. Only a top-level
    /// [`SettingKind::String`] setting may declare it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<SettingNetwork>,
    /// Port used when a [`Self::network`] value names none: required for a
    /// bare `tcp` host, and replaces 443 for a bare `fetch` host. Allowed only
    /// with `network`; 1-65535.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_port: Option<u16>,
    /// Whether the library makes the value itself: [`GENERATED_SECRET_BYTES`]
    /// random bytes in base64url, sealed before the plugin first gets them
    /// and the same from then on. Nobody can set or read it; clearing it
    /// makes a new one. Only a top-level [`SettingKind::Secret`] entry that
    /// is not [`Self::required`] may declare it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generated: bool,
}

impl SettingSpec {
    /// Label for UI, falling back to the key.
    #[must_use]
    pub fn label_or_key(&self) -> &str {
        if self.label.is_empty() {
            &self.key
        } else {
            &self.label
        }
    }

    /// True for [`SettingKind::Secret`].
    #[must_use]
    pub fn is_secret(&self) -> bool {
        self.kind == SettingKind::Secret
    }

    /// Checks `value` against this entry's kind.
    ///
    /// # Errors
    ///
    /// Returns a message naming the key when the value does not fit.
    pub fn check_value(&self, value: &Value) -> Result<(), String> {
        let key = &self.key;
        match self.kind {
            SettingKind::Secret => Err(format!(
                "setting `{key}` is a secret; store it through the secrets binding"
            )),
            SettingKind::Bool => value
                .as_bool()
                .map(|_| ())
                .ok_or_else(|| format!("setting `{key}` must be a boolean")),
            SettingKind::Integer => value
                .as_i64()
                .map(|_| ())
                .ok_or_else(|| format!("setting `{key}` must be an integer")),
            SettingKind::String => match value.as_str() {
                Some(text) if text.len() <= MAX_SETTING_STRING_BYTES && !text.contains('\0') => {
                    Ok(())
                }
                Some(_) => Err(format!(
                    "setting `{key}` must be at most {MAX_SETTING_STRING_BYTES} bytes"
                )),
                None => Err(format!("setting `{key}` must be a string")),
            },
            SettingKind::Enum => match value.as_str() {
                Some(text) if self.values.iter().any(|v| v.id == text) => Ok(()),
                _ => Err(format!(
                    "setting `{key}` must be one of: {}",
                    self.values
                        .iter()
                        .map(|v| v.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            },
            SettingKind::Table => self.check_rows(value),
            SettingKind::Account => match value.as_str() {
                // Empty means no account is chosen.
                Some(text)
                    if text.len() <= MAX_SETTING_STRING_BYTES
                        && !text.chars().any(char::is_control) =>
                {
                    Ok(())
                }
                Some(_) => Err(format!(
                    "setting `{key}` must name an account (at most {MAX_SETTING_STRING_BYTES} bytes, no control characters)"
                )),
                None => Err(format!("setting `{key}` must be an account id string")),
            },
        }
    }

    /// Column entry for `key` of a table setting.
    #[must_use]
    pub fn column(&self, key: &str) -> Option<&SettingSpec> {
        self.columns.iter().find(|column| column.key == key)
    }

    /// Checks a table value: an array of at most [`MAX_TABLE_ROWS`] objects
    /// whose keys are declared columns holding values of the column's kind,
    /// with every required column filled by the row or the column default.
    ///
    /// # Errors
    ///
    /// Returns a message naming the setting, the row (counted from 1) and
    /// the column.
    fn check_rows(&self, value: &Value) -> Result<(), String> {
        let key = &self.key;
        let Some(rows) = value.as_array() else {
            return Err(format!("setting `{key}` must be an array of rows"));
        };
        if rows.len() > MAX_TABLE_ROWS {
            return Err(format!(
                "setting `{key}` may hold at most {MAX_TABLE_ROWS} rows"
            ));
        }
        for (index, row) in rows.iter().enumerate() {
            let number = index + 1;
            let Some(fields) = row.as_object() else {
                return Err(format!("setting `{key}` row {number} must be an object"));
            };
            for (field, cell) in fields {
                let column = self.column(field).ok_or_else(|| {
                    format!("setting `{key}` row {number}: column `{field}` is not declared")
                })?;
                column
                    .check_value(cell)
                    .map_err(|err| format!("setting `{key}` row {number}: {err}"))?;
            }
            for column in &self.columns {
                if column.required && column.default.is_none() && !fields.contains_key(&column.key)
                {
                    return Err(format!(
                        "setting `{key}` row {number}: column `{}` is required",
                        column.key
                    ));
                }
            }
        }
        Ok(())
    }

    /// A stored value brought to the current declaration: for a table, row
    /// fields of columns no longer declared are dropped and missing columns
    /// with a default are filled; other kinds come back unchanged.
    #[must_use]
    pub fn normalize_value(&self, value: &Value) -> Value {
        if self.kind != SettingKind::Table {
            return value.clone();
        }
        let Some(rows) = value.as_array() else {
            return value.clone();
        };
        Value::Array(
            rows.iter()
                .map(|row| {
                    let Some(fields) = row.as_object() else {
                        return row.clone();
                    };
                    let mut out = serde_json::Map::new();
                    for column in &self.columns {
                        if let Some(cell) = fields.get(&column.key).or(column.default.as_ref()) {
                            out.insert(column.key.clone(), cell.clone());
                        }
                    }
                    Value::Object(out)
                })
                .collect(),
        )
    }

    /// Validates a table's column declarations.
    ///
    /// # Errors
    ///
    /// Returns a message describing the first failed rule.
    fn validate_columns(&self) -> Result<(), String> {
        let key = &self.key;
        if self.kind != SettingKind::Table {
            if self.columns.is_empty() {
                return Ok(());
            }
            return Err(format!(
                "setting `{key}` declares `columns` but is not a table"
            ));
        }
        if self.columns.is_empty() {
            return Err(format!("table setting `{key}` must declare `columns`"));
        }
        if self.columns.len() > MAX_TABLE_COLUMNS {
            return Err(format!(
                "table setting `{key}` declares more than {MAX_TABLE_COLUMNS} columns"
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for column in &self.columns {
            let name = &column.key;
            if !is_valid_setting_key(name) {
                return Err(format!(
                    "table setting `{key}` column `{name}` must match ^[a-z][a-z0-9_]{{0,63}}$"
                ));
            }
            if !seen.insert(name.as_str()) {
                return Err(format!(
                    "table setting `{key}` column `{name}` is duplicated"
                ));
            }
            if !column.kind.is_scalar() {
                return Err(format!(
                    "table setting `{key}` column `{name}` must be a string, bool, integer or enum"
                ));
            }
            if !column.columns.is_empty() {
                return Err(format!(
                    "table setting `{key}` column `{name}` may not declare columns"
                ));
            }
            if column.network.is_some() || column.default_port.is_some() {
                return Err(format!(
                    "table setting `{key}` column `{name}` may not declare `network` or \
                     `default_port`"
                ));
            }
            if column.generated {
                return Err(format!(
                    "table setting `{key}` column `{name}` may not be `generated`"
                ));
            }
            column
                .validate_values()
                .map_err(|err| format!("table setting `{key}`: {err}"))?;
            if let Some(default) = &column.default {
                column
                    .check_value(default)
                    .map_err(|err| format!("table setting `{key}` column default: {err}"))?;
            }
        }
        Ok(())
    }

    /// Validates `network` and `default_port`: only on a string setting, and
    /// the port only beside `network`.
    ///
    /// # Errors
    ///
    /// Returns a message describing the first failed rule.
    fn validate_network(&self) -> Result<(), String> {
        let key = &self.key;
        match (self.network, self.default_port) {
            (None, None) => Ok(()),
            (None, Some(_)) => Err(format!(
                "setting `{key}` declares `default_port` without `network`"
            )),
            (Some(_), _) if self.kind != SettingKind::String => Err(format!(
                "setting `{key}` declares `network` but is not a string"
            )),
            (Some(_), Some(0)) => Err(format!("setting `{key}` `default_port` must be 1-65535")),
            (Some(_), _) => Ok(()),
        }
    }

    /// Validates `generated`: only on a secret, which cannot be `required`
    /// too, because it is never missing.
    ///
    /// # Errors
    ///
    /// Returns a message describing the first failed rule.
    fn validate_generated(&self) -> Result<(), String> {
        let key = &self.key;
        if !self.generated {
            return Ok(());
        }
        if !self.is_secret() {
            return Err(format!(
                "setting `{key}` declares `generated` but is not a secret"
            ));
        }
        if self.required {
            return Err(format!(
                "setting `{key}` is `generated`, so it may not be `required`"
            ));
        }
        Ok(())
    }

    /// Validates the `values` list: present and well formed for an enum,
    /// absent for every other kind.
    ///
    /// # Errors
    ///
    /// Returns a message describing the first failed rule.
    fn validate_values(&self) -> Result<(), String> {
        let key = &self.key;
        if self.kind == SettingKind::Enum {
            if self.values.is_empty() {
                return Err(format!("enum setting `{key}` must declare `values`"));
            }
            if self.values.len() > MAX_SETTING_VALUES {
                return Err(format!(
                    "enum setting `{key}` declares more than {MAX_SETTING_VALUES} values"
                ));
            }
            let mut ids = std::collections::HashSet::new();
            for value in &self.values {
                if value.id.is_empty() || value.id.len() > MAX_SETTING_STRING_BYTES {
                    return Err(format!("enum setting `{key}` has an invalid value id"));
                }
                if !ids.insert(value.id.as_str()) {
                    return Err(format!(
                        "enum setting `{key}` value `{}` is duplicated",
                        value.id
                    ));
                }
            }
        } else if !self.values.is_empty() {
            return Err(format!(
                "setting `{key}` declares `values` but is not an enum"
            ));
        }
        Ok(())
    }
}

/// Grammar for setting keys and secret names: `^[a-z][a-z0-9_]{0,63}$`.
#[must_use]
pub fn is_valid_setting_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && key.len() <= 64
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

/// The ordered `[[settings]]` list of one plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSchema {
    /// Entries in declaration order.
    #[serde(default)]
    pub settings: Vec<SettingSpec>,
}

impl SettingsSchema {
    /// Wraps a declared list without validating it.
    #[must_use]
    pub fn new(settings: Vec<SettingSpec>) -> Self {
        Self { settings }
    }

    /// Validates the declaration itself.
    ///
    /// `config_binding` / `secrets_binding` say whether the manifest declares
    /// `[vars]` / `[secrets]`; non-secret entries need the former and secret
    /// entries the latter, because that is how values reach the guest.
    ///
    /// # Errors
    ///
    /// Returns a message describing the first failed rule.
    pub fn validate(&self, config_binding: bool, secrets_binding: bool) -> Result<(), String> {
        if self.settings.len() > MAX_SETTINGS {
            return Err(format!("at most {MAX_SETTINGS} settings may be declared"));
        }
        let mut seen = std::collections::HashSet::new();
        // Key of the first `type = "account"` entry, to name it when a second one appears.
        let mut first_picker: Option<&str> = None;
        for spec in &self.settings {
            let key = &spec.key;
            if !is_valid_setting_key(key) {
                return Err(format!(
                    "settings key `{key}` must match ^[a-z][a-z0-9_]{{0,63}}$"
                ));
            }
            if !seen.insert(key.as_str()) {
                return Err(format!("settings key `{key}` is duplicated"));
            }
            spec.validate_values()?;
            spec.validate_columns()?;
            spec.validate_network()?;
            spec.validate_generated()?;
            if spec.kind == SettingKind::Account {
                if let Some(first) = first_picker {
                    return Err(format!(
                        "account setting `{key}` duplicates `{first}`: declare at most one"
                    ));
                }
                first_picker = Some(key);
                if spec.default.is_some() {
                    return Err(format!("account setting `{key}` may not declare a default"));
                }
            }
            if spec.kind == SettingKind::Secret {
                if spec.default.is_some() {
                    return Err(format!("secret setting `{key}` may not declare a default"));
                }
                if !secrets_binding {
                    return Err(format!(
                        "secret setting `{key}` requires the `[secrets]` binding"
                    ));
                }
            } else {
                if !config_binding {
                    return Err(format!("setting `{key}` requires the `[vars]` binding"));
                }
                if let Some(default) = &spec.default {
                    spec.check_value(default)
                        .map_err(|err| format!("default for {err}"))?;
                }
            }
        }
        Ok(())
    }

    /// The one [`SettingKind::Account`] entry, when declared.
    #[must_use]
    pub fn account_setting(&self) -> Option<&SettingSpec> {
        self.settings
            .iter()
            .find(|spec| spec.kind == SettingKind::Account)
    }

    /// Entry for `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&SettingSpec> {
        self.settings.iter().find(|spec| spec.key == key)
    }

    /// True when no entries are declared.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.settings.is_empty()
    }

    /// Non-secret entries, in order.
    pub fn config_entries(&self) -> impl Iterator<Item = &SettingSpec> {
        self.settings.iter().filter(|spec| !spec.is_secret())
    }

    /// Secret entries, in order.
    pub fn secret_entries(&self) -> impl Iterator<Item = &SettingSpec> {
        self.settings.iter().filter(|spec| spec.is_secret())
    }

    /// Defaults for non-secret entries that declare one.
    #[must_use]
    pub fn defaults(&self) -> BTreeMap<String, Value> {
        self.config_entries()
            .filter_map(|spec| {
                spec.default
                    .as_ref()
                    .map(|v| (spec.key.clone(), spec.normalize_value(v)))
            })
            .collect()
    }

    /// `describe().configOptions` projection: every non-secret entry, with
    /// enum values listed and other kinds as free-form.
    #[must_use]
    pub fn config_options(&self) -> Vec<ConfigOption> {
        self.config_entries()
            .map(|spec| ConfigOption {
                key: spec.key.clone(),
                label: spec.label_or_key().to_string(),
                values: spec
                    .values
                    .iter()
                    .map(|value| ConfigOptionValue {
                        id: value.id.clone(),
                        label: if value.label.is_empty() {
                            value.id.clone()
                        } else {
                            value.label.clone()
                        },
                    })
                    .collect(),
            })
            .collect()
    }

    /// Checks one document setting against the schema.
    ///
    /// # Errors
    ///
    /// Unknown keys, secrets given as plain values, and type mismatches are
    /// rejected with a message naming the key.
    pub fn check_setting(&self, key: &str, value: &Value) -> Result<(), String> {
        match self.get(key) {
            Some(spec) => spec.check_value(value),
            None => Err(format!("setting `{key}` is not declared by the plugin")),
        }
    }

    /// Checks one secret ref key against the schema: a secret somebody sets.
    ///
    /// # Errors
    ///
    /// Returns a message when `key` is not a declared secret, or is one the
    /// library makes itself.
    pub fn check_secret_key(&self, key: &str) -> Result<(), String> {
        match self.get(key) {
            Some(spec) if spec.is_secret() && spec.generated => Err(format!(
                "secret `{key}` is made by the library and cannot be set"
            )),
            Some(spec) if spec.is_secret() => Ok(()),
            Some(_) => Err(format!("setting `{key}` is not a secret")),
            None => Err(format!("secret `{key}` is not declared by the plugin")),
        }
    }

    /// Keys of the secrets the library makes itself.
    pub fn generated_secret_keys(&self) -> impl Iterator<Item = &str> {
        self.secret_entries()
            .filter(|spec| spec.generated)
            .map(|spec| spec.key.as_str())
    }

    /// Keys of `secret` entries marked `required`.
    pub fn required_secret_keys(&self) -> impl Iterator<Item = &str> {
        self.secret_entries()
            .filter(|spec| spec.required)
            .map(|spec| spec.key.as_str())
    }

    /// Merges `settings` over the schema defaults and reports missing
    /// required keys.
    ///
    /// Keys the schema does not declare are dropped and returned in
    /// `dropped`; declared keys whose value no longer fits the entry's kind
    /// (a type or enum change after an upgrade) are left out of `config` and
    /// returned in `invalid`, so the default applies instead. Table rows are
    /// first brought to the current columns with
    /// [`SettingSpec::normalize_value`], so a removed column does not
    /// invalidate them. A required key
    /// with neither a usable value nor a default is `missing`.
    #[must_use]
    pub fn effective_config(&self, settings: &BTreeMap<String, Value>) -> EffectiveConfig {
        let mut config = self.defaults();
        let mut dropped = Vec::new();
        let mut invalid = Vec::new();
        for (key, value) in settings {
            match self.get(key) {
                Some(spec) if !spec.is_secret() => {
                    let value = spec.normalize_value(value);
                    if spec.check_value(&value).is_ok() {
                        config.insert(key.clone(), value);
                    } else {
                        invalid.push(key.clone());
                    }
                }
                _ => dropped.push(key.clone()),
            }
        }
        let missing = self
            .config_entries()
            .filter(|spec| spec.required && !config.contains_key(&spec.key))
            .map(|spec| spec.key.clone())
            .collect();
        EffectiveConfig {
            config,
            dropped,
            invalid,
            missing,
        }
    }
}

/// Result of [`SettingsSchema::effective_config`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectiveConfig {
    /// Values delivered as `CONFIG`.
    pub config: BTreeMap<String, Value>,
    /// Document keys the schema does not declare.
    pub dropped: Vec<String>,
    /// Declared keys whose stored value does not fit the entry's kind.
    pub invalid: Vec<String>,
    /// Required keys with neither a usable value nor a default.
    pub missing: Vec<String>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc)]

    use super::*;

    fn spec(key: &str, kind: SettingKind) -> SettingSpec {
        SettingSpec {
            key: key.into(),
            label: String::new(),
            kind,
            values: Vec::new(),
            default: None,
            required: false,
            description: None,
            columns: Vec::new(),
            network: None,
            default_port: None,
            generated: false,
        }
    }

    #[test]
    fn only_a_secret_nobody_sets_is_generated() {
        let check = |spec: SettingSpec| SettingsSchema::new(vec![spec]).validate(true, true);
        let key = SettingSpec {
            generated: true,
            ..spec("signing_key", SettingKind::Secret)
        };
        assert_eq!(check(key.clone()), Ok(()));
        for refused in [
            SettingSpec {
                required: true,
                ..key.clone()
            },
            SettingSpec {
                kind: SettingKind::String,
                ..key.clone()
            },
            SettingSpec {
                columns: vec![SettingSpec {
                    generated: true,
                    ..spec("host", SettingKind::String)
                }],
                ..spec("servers", SettingKind::Table)
            },
        ] {
            assert!(check(refused.clone()).is_err(), "{refused:?}");
        }
        let schema = SettingsSchema::new(vec![key, spec("token", SettingKind::Secret)]);
        assert_eq!(
            schema.generated_secret_keys().collect::<Vec<_>>(),
            ["signing_key"]
        );
        assert!(schema.check_secret_key("token").is_ok());
        assert!(schema.check_secret_key("signing_key").is_err());
    }

    fn enum_spec(key: &str, ids: &[&str], default: Option<&str>) -> SettingSpec {
        SettingSpec {
            values: ids
                .iter()
                .map(|id| SettingValueSpec {
                    id: (*id).into(),
                    label: String::new(),
                })
                .collect(),
            default: default.map(|d| Value::String(d.into())),
            ..spec(key, SettingKind::Enum)
        }
    }

    #[test]
    fn network_settings_are_strings_with_an_optional_port() {
        let ok = |spec: SettingSpec| SettingsSchema::new(vec![spec]).validate(true, true);
        let url = SettingSpec {
            network: Some(SettingNetwork::Fetch),
            ..spec("server_url", SettingKind::String)
        };
        assert!(ok(url.clone()).is_ok());
        let db = SettingSpec {
            network: Some(SettingNetwork::Tcp),
            default_port: Some(5432),
            ..spec("host", SettingKind::String)
        };
        assert!(ok(db.clone()).is_ok());
        assert!(ok(SettingSpec {
            default_port: Some(0),
            ..db.clone()
        })
        .is_err());
        assert!(ok(SettingSpec {
            network: None,
            ..db.clone()
        })
        .is_err());
        assert!(ok(SettingSpec {
            kind: SettingKind::Integer,
            ..url.clone()
        })
        .is_err());
        let table = SettingSpec {
            columns: vec![url],
            ..spec("servers", SettingKind::Table)
        };
        assert!(ok(table).is_err(), "a table column may not declare network");
        let parsed: SettingsSchema = toml::from_str(
            "[[settings]]\nkey = \"host\"\ntype = \"string\"\nnetwork = \"tcp\"\ndefault_port = 5432\n",
        )
        .expect("toml");
        assert_eq!(parsed.settings[0], db);
    }

    #[test]
    fn toml_shape_parses() {
        let text = r#"
            [[settings]]
            key = "bitrate"
            label = "Bitrate"
            type = "enum"
            values = [{ id = "high", label = "High" }, { id = "normal" }]
            default = "high"

            [[settings]]
            key = "token"
            type = "secret"
        "#;
        let schema: SettingsSchema = toml::from_str(text).unwrap();
        schema.validate(true, true).unwrap();
        assert_eq!(schema.settings.len(), 2);
        assert_eq!(
            schema.defaults().get("bitrate"),
            Some(&Value::String("high".into()))
        );
        let options = schema.config_options();
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].values[1].label, "normal");
    }

    #[test]
    fn validation_rules() {
        let bad_key = SettingsSchema::new(vec![spec("Bad", SettingKind::String)]);
        assert!(bad_key.validate(true, true).is_err());
        let dup = SettingsSchema::new(vec![
            spec("a", SettingKind::String),
            spec("a", SettingKind::Bool),
        ]);
        assert!(dup.validate(true, true).is_err());
        let empty_enum = SettingsSchema::new(vec![spec("a", SettingKind::Enum)]);
        assert!(empty_enum.validate(true, true).is_err());
        let bad_default = SettingsSchema::new(vec![enum_spec("a", &["x"], Some("y"))]);
        assert!(bad_default.validate(true, true).is_err());
        let secret_default = SettingsSchema::new(vec![SettingSpec {
            default: Some(Value::String("x".into())),
            ..spec("s", SettingKind::Secret)
        }]);
        assert!(secret_default.validate(true, true).is_err());
        let needs_secrets = SettingsSchema::new(vec![spec("s", SettingKind::Secret)]);
        assert!(needs_secrets.validate(true, false).is_err());
        let needs_vars = SettingsSchema::new(vec![spec("a", SettingKind::String)]);
        assert!(needs_vars.validate(false, true).is_err());
        assert!(needs_vars.validate(true, false).is_ok());
    }

    #[test]
    fn check_setting_and_effective_config() {
        let schema = SettingsSchema::new(vec![
            enum_spec("bitrate", &["high", "normal"], Some("high")),
            SettingSpec {
                required: true,
                ..spec("bucket", SettingKind::String)
            },
            spec("path_style", SettingKind::Bool),
            spec("token", SettingKind::Secret),
        ]);
        schema.validate(true, true).unwrap();
        assert!(schema
            .check_setting("bitrate", &Value::String("low".into()))
            .is_err());
        assert!(schema
            .check_setting("path_style", &Value::Bool(true))
            .is_ok());
        assert!(schema
            .check_setting("path_style", &Value::String("yes".into()))
            .is_err());
        assert!(schema
            .check_setting("token", &Value::String("x".into()))
            .is_err());
        assert!(schema.check_setting("nope", &Value::Bool(true)).is_err());
        assert!(schema.check_secret_key("token").is_ok());
        assert!(schema.check_secret_key("bucket").is_err());

        let mut doc = BTreeMap::new();
        doc.insert("path_style".to_string(), Value::Bool(true));
        doc.insert("stale".to_string(), Value::Bool(true));
        let effective = schema.effective_config(&doc);
        assert_eq!(
            effective.config.get("bitrate"),
            Some(&Value::String("high".into()))
        );
        assert_eq!(effective.config.get("path_style"), Some(&Value::Bool(true)));
        assert_eq!(effective.dropped, vec!["stale".to_string()]);
        assert!(effective.invalid.is_empty());
        assert_eq!(effective.missing, vec!["bucket".to_string()]);

        // A value that no longer fits its entry falls back to the default and
        // is reported; a required one with no default is missing.
        doc.insert("bitrate".to_string(), Value::String("low".into()));
        doc.insert("bucket".to_string(), Value::Bool(false));
        let effective = schema.effective_config(&doc);
        assert_eq!(
            effective.config.get("bitrate"),
            Some(&Value::String("high".into()))
        );
        assert!(!effective.config.contains_key("bucket"));
        assert_eq!(
            effective.invalid,
            vec!["bitrate".to_string(), "bucket".to_string()]
        );
        assert_eq!(effective.missing, vec!["bucket".to_string()]);
        let required_secret = SettingsSchema::new(vec![SettingSpec {
            required: true,
            ..spec("token", SettingKind::Secret)
        }]);
        assert_eq!(
            required_secret.required_secret_keys().collect::<Vec<_>>(),
            vec!["token"]
        );
    }

    fn mappings_spec() -> SettingSpec {
        SettingSpec {
            columns: vec![
                SettingSpec {
                    required: true,
                    ..spec("library", SettingKind::String)
                },
                spec("prefix", SettingKind::String),
                SettingSpec {
                    default: Some(Value::Bool(true)),
                    ..spec("watch", SettingKind::Bool)
                },
                enum_spec("mode", &["read", "write"], None),
            ],
            ..spec("mappings", SettingKind::Table)
        }
    }

    #[test]
    fn table_toml_shape_parses() {
        let text = r#"
            [[settings]]
            key = "mappings"
            type = "table"
            default = [{ library = "main" }]

            [[settings.columns]]
            key = "library"
            type = "string"
            required = true

            [[settings.columns]]
            key = "watch"
            type = "bool"
            default = true
        "#;
        let schema: SettingsSchema = toml::from_str(text).unwrap();
        schema.validate(true, true).unwrap();
        let spec = schema.get("mappings").unwrap();
        assert_eq!(spec.kind.as_str(), "table");
        assert_eq!(spec.columns.len(), 2);
        assert!(spec.column("watch").is_some());
        assert!(spec.column("absent").is_none());
    }

    #[test]
    fn table_rows_are_checked() {
        let spec = mappings_spec();
        assert!(spec
            .check_value(&serde_json::json!([{ "library": "a", "mode": "read" }, { "library": "b", "watch": false }]))
            .is_ok());
        assert!(spec.check_value(&serde_json::json!([])).is_ok());
        let err = spec.check_value(&serde_json::json!({})).unwrap_err();
        assert!(err.contains("array of rows"), "{err}");
        let err = spec.check_value(&serde_json::json!(["a"])).unwrap_err();
        assert!(err.contains("row 1 must be an object"), "{err}");
        let err = spec
            .check_value(&serde_json::json!([{ "library": "a" }, { "prefix": "x/" }]))
            .unwrap_err();
        assert!(err.contains("row 2: column `library` is required"), "{err}");
        let err = spec
            .check_value(&serde_json::json!([{ "library": "a", "extra": 1 }]))
            .unwrap_err();
        assert!(err.contains("`extra` is not declared"), "{err}");
        let err = spec
            .check_value(&serde_json::json!([{ "library": 7 }]))
            .unwrap_err();
        assert!(err.contains("row 1"), "{err}");
        let err = spec
            .check_value(&serde_json::json!([{ "library": "a", "mode": "both" }]))
            .unwrap_err();
        assert!(err.contains("row 1"), "{err}");
        let many: Vec<Value> = (0..=MAX_TABLE_ROWS)
            .map(|_| serde_json::json!({ "library": "a" }))
            .collect();
        let err = spec.check_value(&Value::Array(many)).unwrap_err();
        assert!(err.contains("at most 64 rows"), "{err}");
    }

    #[test]
    fn table_rows_normalize_to_current_columns() {
        let table = mappings_spec();
        let stored = serde_json::json!([
            { "library": "a", "retired": "x" },
            { "library": "b", "watch": false },
        ]);
        assert!(table.check_value(&stored).is_err());
        let normalized = table.normalize_value(&stored);
        assert_eq!(
            normalized,
            serde_json::json!([
                { "library": "a", "watch": true },
                { "library": "b", "watch": false },
            ])
        );
        assert!(table.check_value(&normalized).is_ok());
        // Other kinds and malformed values come back unchanged.
        assert_eq!(
            table.normalize_value(&serde_json::json!("x")),
            serde_json::json!("x")
        );
        let scalar = spec("name", SettingKind::String);
        assert_eq!(
            scalar.normalize_value(&serde_json::json!("x")),
            serde_json::json!("x")
        );

        let schema = SettingsSchema::new(vec![table]);
        let mut doc = BTreeMap::new();
        doc.insert("mappings".to_string(), stored);
        let effective = schema.effective_config(&doc);
        assert!(effective.invalid.is_empty());
        assert_eq!(effective.config.get("mappings"), Some(&normalized));

        // A table-level default is normalized the same way when unset.
        let defaulted = SettingSpec {
            default: Some(serde_json::json!([{ "library": "main", "prefix": "" }])),
            ..mappings_spec()
        };
        let schema = SettingsSchema::new(vec![defaulted]);
        let expected = serde_json::json!([{ "library": "main", "prefix": "", "watch": true }]);
        assert_eq!(schema.defaults().get("mappings"), Some(&expected));
        assert_eq!(
            schema
                .effective_config(&BTreeMap::new())
                .config
                .get("mappings"),
            Some(&expected)
        );
    }

    #[test]
    fn table_columns_are_validated() {
        let ok = SettingsSchema::new(vec![mappings_spec()]);
        ok.validate(true, true).unwrap();

        let no_columns = SettingsSchema::new(vec![spec("mappings", SettingKind::Table)]);
        let err = no_columns.validate(true, true).unwrap_err();
        assert!(err.contains("must declare `columns`"), "{err}");

        let stray = SettingsSchema::new(vec![SettingSpec {
            columns: vec![spec("a", SettingKind::String)],
            ..spec("name", SettingKind::String)
        }]);
        let err = stray.validate(true, true).unwrap_err();
        assert!(err.contains("is not a table"), "{err}");

        let with = |columns: Vec<SettingSpec>| {
            SettingsSchema::new(vec![SettingSpec {
                columns,
                ..spec("mappings", SettingKind::Table)
            }])
            .validate(true, true)
            .unwrap_err()
        };
        assert!(with(vec![spec("Bad", SettingKind::String)]).contains("must match"));
        assert!(with(vec![
            spec("a", SettingKind::String),
            spec("a", SettingKind::Bool)
        ])
        .contains("duplicated"));
        assert!(with(vec![spec("a", SettingKind::Secret)]).contains("must be a string"));
        assert!(with(vec![spec("a", SettingKind::Table)]).contains("must be a string"));
        assert!(with(vec![SettingSpec {
            columns: vec![spec("b", SettingKind::String)],
            ..spec("a", SettingKind::String)
        }])
        .contains("may not declare columns"));
        assert!(with(vec![spec("a", SettingKind::Enum)]).contains("must declare `values`"));
        assert!(with(vec![SettingSpec {
            default: Some(Value::Bool(true)),
            ..spec("a", SettingKind::String)
        }])
        .contains("column default"));
        let too_many = (0..=MAX_TABLE_COLUMNS)
            .map(|n| spec(&format!("c{n}"), SettingKind::String))
            .collect();
        assert!(with(too_many).contains("more than 16 columns"));

        let bad_default = SettingsSchema::new(vec![SettingSpec {
            default: Some(serde_json::json!([{ "prefix": "x/" }])),
            ..mappings_spec()
        }]);
        assert!(bad_default.validate(true, true).is_err());
    }

    #[test]
    fn account_settings_take_one_account_id_and_no_default() {
        let account = spec("lookup_account", SettingKind::Account);
        assert_eq!(account.kind.as_str(), "account");
        assert!(!account.kind.is_scalar());
        account.check_value(&serde_json::json!("reader-1")).unwrap();
        account.check_value(&serde_json::json!("")).unwrap();
        for bad in [
            serde_json::json!("a\nb"),
            serde_json::json!(3),
            serde_json::json!("x".repeat(MAX_SETTING_STRING_BYTES + 1)),
        ] {
            assert!(account.check_value(&bad).is_err(), "{bad}");
        }

        let schema = SettingsSchema::new(vec![account.clone()]);
        schema.validate(true, false).unwrap();
        assert_eq!(
            schema.account_setting().map(|spec| spec.key.as_str()),
            Some("lookup_account")
        );

        let two = SettingsSchema::new(vec![account.clone(), spec("other", SettingKind::Account)]);
        let err = two.validate(true, false).unwrap_err();
        assert!(err.contains("at most one"), "{err}");

        let defaulted = SettingsSchema::new(vec![SettingSpec {
            default: Some(serde_json::json!("reader-1")),
            ..account
        }]);
        let err = defaulted.validate(true, false).unwrap_err();
        assert!(err.contains("may not declare a default"), "{err}");

        let as_column = SettingsSchema::new(vec![SettingSpec {
            columns: vec![spec("who", SettingKind::Account)],
            ..spec("rows", SettingKind::Table)
        }]);
        assert!(as_column.validate(true, false).is_err());
    }
}
