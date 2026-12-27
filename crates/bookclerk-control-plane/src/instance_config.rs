//! Typed plugin-instance configuration and CONFIG / SECRETS resolution.
//!
//! The document address is [`DocumentKey::plugin_instance`]. A document holds
//! only the operator's overrides and secret ref names; the plugin's pinned
//! `[[settings]]` schema (see [`super::schemas`]) supplies types, enum values,
//! and defaults. Validation takes that schema and nothing else: no plugin
//! family, entrypoint, alias, or node id, and no per-plugin allowlist in the
//! node.

use crate::EntityKind;
use std::collections::BTreeMap;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use bookclerk_plugin_abi::{
    is_valid_setting_key, ExtensibleConfig, SettingsSchema, GENERATED_SECRET_BYTES,
    MAX_TABLE_COLUMNS, MAX_TABLE_ROWS,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::documents::{
    apply_document_replacement, import_if_absent, load_document, ConfigActor, DocumentKey,
    DocumentReplacement, ReplaceOutcome, StoredDocument,
};
use super::instances::{list_plugin_instances_for_key, load_plugin_instance, PluginInstanceId};
use crate::error::{LibraryError, Result};
use crate::secrets::{
    build_sealed_record, delete_secret, get_secret, insert_secret_if_absent, secret_account_type,
    secret_kind, unseal_secret, upsert_secret, EncryptedSecretRecord, FORMAT_SEALED_V2,
};
use crate::store::LibraryStore;

/// Domain schema of [`PluginInstanceConfigV1`].
pub const PLUGIN_INSTANCE_CONFIG_SCHEMA_VERSION: i64 = 1;

/// Maximum settings in one schema-1 document.
pub const MAX_INSTANCE_SETTINGS: usize = 32;

/// Maximum secret refs in one schema-1 document.
pub const MAX_INSTANCE_SECRET_REFS: usize = 16;

/// Maximum UTF-8 size of one string setting.
pub const MAX_INSTANCE_SETTING_BYTES: usize = 1024;

/// Maximum UTF-8 size of one secret: room for a small key file in base64,
/// such as a Widevine device file. As a JSON string it may be twice this
/// ([`replace_instance_config_and_secrets`]), so [`MAX_INSTANCE_SECRET_REFS`] of the largest
/// still fit in one node frame, whatever characters they escape.
pub const MAX_INSTANCE_SECRET_BYTES: usize = 16 * 1024;

/// One setting value: a scalar, or the rows of a table setting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(untagged)]
#[schema(example = "/srv/audiobooks")]
pub enum SettingValue {
    /// JSON boolean.
    Bool(bool),
    /// Finite JSON number: an integer kind stores an `i64`, so the schema
    /// is an unformatted `number` rather than a `double`.
    #[schema(value_type = SettingNumber)]
    Number(serde_json::Number),
    /// JSON string, at most 1024 bytes.
    String(String),
    /// Rows of a table setting: each row maps a column key to a scalar cell.
    /// Rows are records rather than positional lists, so a column added to
    /// the declaration later keeps existing rows valid.
    Rows(Vec<BTreeMap<String, SettingCell>>),
}

impl SettingValue {
    /// The value as JSON, the form `CONFIG` and the API carry.
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            Self::Bool(flag) => Value::Bool(*flag),
            Self::Number(number) => Value::Number(number.clone()),
            Self::String(text) => Value::String(text.clone()),
            Self::Rows(rows) => Value::Array(
                rows.iter()
                    .map(|row| {
                        Value::Object(
                            row.iter()
                                .map(|(column, cell)| (column.clone(), cell.to_json()))
                                .collect(),
                        )
                    })
                    .collect(),
            ),
        }
    }
}

/// One cell of a table setting row: the scalar kinds only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum SettingCell {
    /// JSON boolean.
    Bool(bool),
    /// Finite JSON number; an integer for integer columns.
    #[schema(value_type = SettingNumber)]
    Number(serde_json::Number),
    /// JSON string, at most 1024 bytes.
    String(String),
}

impl SettingCell {
    /// The cell as JSON.
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            Self::Bool(flag) => Value::Bool(*flag),
            Self::Number(number) => Value::Number(number.clone()),
            Self::String(text) => Value::String(text.clone()),
        }
    }
}

/// Schema-only stand-in for [`SettingValue::Number`]: a JSON number with no
/// format, since an integer setting is an `i64` that a `double` cannot
/// always hold exactly. Never constructed; the variant keeps its
/// [`serde_json::Number`].
#[allow(dead_code)]
pub struct SettingNumber;

impl utoipa::PartialSchema for SettingNumber {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        use utoipa::openapi::schema::{ObjectBuilder, Type};
        ObjectBuilder::new()
            .schema_type(Type::Number)
            .description(Some(
                "A finite JSON number; an integer for integer settings.",
            ))
            .examples([serde_json::json!(8)])
            .into()
    }
}

impl utoipa::ToSchema for SettingNumber {}

/// A name in `encrypted_secrets`. The ciphertext is not part of the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct InstanceSecretRefV1 {
    /// Key in the `SECRETS` object delivered to the guest.
    #[schema(example = "api_token")]
    pub key: String,
    /// `encrypted_secrets.name` for this instance.
    #[schema(example = "api_token")]
    pub name: String,
}

/// Schema-1 plugin instance configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginInstanceConfigV1 {
    /// Operator settings. Keys match `^[a-z][a-z0-9_]{0,63}$`.
    pub settings: BTreeMap<String, SettingValue>,
    /// Secret names. Values stay in `encrypted_secrets`.
    #[serde(default)]
    pub secret_refs: Vec<InstanceSecretRefV1>,
}

impl PluginInstanceConfigV1 {
    /// Empty settings and no secret refs.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            settings: BTreeMap::new(),
            secret_refs: Vec::new(),
        }
    }

    /// Rejects documents whose settings or secret refs the plugin does not
    /// declare, or whose values do not fit the declared types.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first offending key.
    pub fn validate(&self, schema: &SettingsSchema) -> Result<()> {
        self.validate_shape()?;
        for (key, value) in &self.settings {
            let json = serde_json::to_value(value)
                .map_err(|err| invalid(&format!("encode failed: {err}")))?;
            schema
                .check_setting(key, &json)
                .map_err(|msg| invalid(&msg))?;
        }
        for secret_ref in &self.secret_refs {
            schema
                .check_secret_key(&secret_ref.key)
                .map_err(|msg| invalid(&msg))?;
        }
        Ok(())
    }

    /// Rejects documents this binary will not store regardless of schema:
    /// key grammar, scalar kinds, counts, and size.
    ///
    /// Reads use this so a document written under an older manifest still
    /// loads; spawn drops the keys the current schema no longer declares.
    ///
    /// # Errors
    ///
    /// Returns an error when a key, value, or count fails.
    pub fn validate_shape(&self) -> Result<()> {
        if self.settings.len() > MAX_INSTANCE_SETTINGS {
            return Err(invalid("at most 32 settings are allowed"));
        }
        if self.secret_refs.len() > MAX_INSTANCE_SECRET_REFS {
            return Err(invalid("at most 16 secret refs are allowed"));
        }
        for (key, value) in &self.settings {
            validate_key(key, "setting")?;
            validate_setting_value(value)?;
        }
        let mut seen_keys = BTreeMap::<&str, ()>::new();
        for secret_ref in &self.secret_refs {
            validate_key(&secret_ref.key, "secret ref")?;
            validate_key(&secret_ref.name, "secret name")?;
            if seen_keys.insert(secret_ref.key.as_str(), ()).is_some() {
                return Err(invalid("duplicate secret ref key"));
            }
        }
        let json = self.to_json()?;
        if json.len() > super::documents::MAX_CONFIGURATION_DOCUMENT_BYTES {
            return Err(invalid("document exceeds 16384 bytes"));
        }
        Ok(())
    }

    /// Canonical JSON body stored in `document_json`.
    ///
    /// # Errors
    ///
    /// Returns an error when the body cannot be serialized.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|err| invalid(&format!("encode failed: {err}")))
    }

    /// Settings object delivered as the `CONFIG` payload.
    #[must_use]
    pub fn settings_json(&self) -> Value {
        serde_json::to_value(&self.settings).unwrap_or_else(|_| Value::Object(Default::default()))
    }
}

/// Sets `key` to `value` in `settings`, or removes it when `value` is `None`.
///
/// The CLI and API use this for one-key edits; the full document still goes
/// through [`replace_instance_config`] with the pinned schema.
pub fn set_setting(body: &mut PluginInstanceConfigV1, key: &str, value: Option<SettingValue>) {
    match value {
        Some(value) => {
            body.settings.insert(key.to_string(), value);
        }
        None => {
            body.settings.remove(key);
        }
    }
}

/// Adds a secret ref for `key` whose sealed row is named `key`, replacing an
/// existing ref for the same key.
pub fn set_secret_ref(body: &mut PluginInstanceConfigV1, key: &str) {
    body.secret_refs.retain(|r| r.key != key);
    body.secret_refs.push(InstanceSecretRefV1 {
        key: key.to_string(),
        name: key.to_string(),
    });
    body.secret_refs.sort_by(|a, b| a.key.cmp(&b.key));
}

/// Parses an operator-typed value for `key` according to the schema.
///
/// Enum and string settings take the text as given; `bool` accepts
/// `true`/`false`; `integer` a signed decimal. Secrets are rejected here:
/// add a ref and pass the value to [`replace_instance_config_and_secrets`].
///
/// # Errors
///
/// Returns an error when `key` is unknown or `text` does not fit its kind.
pub fn parse_setting_text(schema: &SettingsSchema, key: &str, text: &str) -> Result<SettingValue> {
    use bookclerk_plugin_abi::SettingKind;
    let spec = schema
        .get(key)
        .ok_or_else(|| invalid(&format!("setting `{key}` is not declared by the plugin")))?;
    let value = match spec.kind {
        SettingKind::Secret => {
            return Err(invalid(&format!(
                "setting `{key}` is a secret; use the secret write path"
            )))
        }
        SettingKind::Bool => match text.trim() {
            "true" | "1" | "yes" | "on" => SettingValue::Bool(true),
            "false" | "0" | "no" | "off" => SettingValue::Bool(false),
            _ => return Err(invalid(&format!("setting `{key}` must be true or false"))),
        },
        SettingKind::Integer => SettingValue::Number(
            text.trim()
                .parse::<i64>()
                .map_err(|_| invalid(&format!("setting `{key}` must be an integer")))?
                .into(),
        ),
        SettingKind::String | SettingKind::Enum => SettingValue::String(text.to_string()),
        // An account id; whether that account exists is checked where the
        // host uses it, since accounts come and go after the setting is saved.
        SettingKind::Account => SettingValue::String(text.trim().to_string()),
        SettingKind::Table => parse_table_text(spec, text)?,
    };
    let json =
        serde_json::to_value(&value).map_err(|err| invalid(&format!("encode failed: {err}")))?;
    spec.check_value(&json).map_err(|msg| invalid(&msg))?;
    Ok(value)
}

/// Parses operator text for a table setting.
///
/// Text starting with `[` is the JSON array of row objects. Anything else is
/// one row in column order, cells separated by `|` (`\|` for a literal bar,
/// `\\` for a backslash); empty cells are left out so the column default
/// applies, and each cell is read the way a scalar setting of that column's
/// kind is.
///
/// # Errors
///
/// Returns an error when the JSON is malformed, a row has more cells than
/// the table has columns, or a cell does not fit its column.
fn parse_table_text(spec: &bookclerk_plugin_abi::SettingSpec, text: &str) -> Result<SettingValue> {
    let key = &spec.key;
    if text.trim_start().starts_with('[') {
        return serde_json::from_str::<SettingValue>(text)
            .ok()
            .filter(|value| matches!(value, SettingValue::Rows(_)))
            .ok_or_else(|| {
                invalid(&format!(
                    "setting `{key}` must be a JSON array of row objects"
                ))
            });
    }
    let cells = split_row_text(text);
    if cells.len() > spec.columns.len() {
        return Err(invalid(&format!(
            "setting `{key}` has {} columns but the row has {} cells",
            spec.columns.len(),
            cells.len()
        )));
    }
    let mut row = BTreeMap::new();
    for (column, cell) in spec.columns.iter().zip(cells) {
        if cell.is_empty() {
            continue;
        }
        let one = SettingsSchema::new(vec![column.clone()]);
        let value = parse_setting_text(&one, &column.key, &cell)
            .map_err(|err| invalid(&format!("setting `{key}`: {err}")))?;
        let cell = match value {
            SettingValue::Bool(flag) => SettingCell::Bool(flag),
            SettingValue::Number(number) => SettingCell::Number(number),
            SettingValue::String(text) => SettingCell::String(text),
            SettingValue::Rows(_) => {
                return Err(invalid(&format!(
                    "setting `{key}` column `{}` is not a scalar",
                    column.key
                )))
            }
        };
        row.insert(column.key.clone(), cell);
    }
    Ok(SettingValue::Rows(vec![row]))
}

/// Splits one row of operator text on unescaped `|`, trimming each cell.
fn split_row_text(text: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some(next @ ('|' | '\\')) => cell.push(next),
                Some(next) => {
                    cell.push('\\');
                    cell.push(next);
                }
                None => cell.push('\\'),
            },
            '|' => cells.push(std::mem::take(&mut cell).trim().to_string()),
            _ => cell.push(ch),
        }
    }
    cells.push(cell.trim().to_string());
    cells
}

/// A parsed instance document plus its revision.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceConfigDocument {
    /// Parsed body.
    pub body: PluginInstanceConfigV1,
    /// Compare-and-swap revision.
    pub revision: i64,
    /// Domain schema version. Schema 1 is the only version this binary applies.
    pub schema_version: i64,
    /// Instance id (`scope_id`).
    pub instance_id: String,
}

/// Loads and parses the instance config document.
///
/// An unknown `schema_version` fails the read. The stored JSON is not rewritten.
///
/// # Errors
///
/// Returns an error when the row is missing, the schema is unknown, or the body is invalid.
pub async fn load_instance_config(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
) -> Result<InstanceConfigDocument> {
    let stored = load_stored(store, instance_id).await?.ok_or_else(|| {
        LibraryError::not_found(
            EntityKind::Configuration,
            format!("of plugin instance {instance_id}"),
        )
    })?;
    parse_instance_config(stored)
}

/// Inserts the document when it is absent.
///
/// An existing row is returned and the seed is not validated again.
///
/// # Errors
///
/// Returns an error when the actor may not import, the body is invalid, or the write fails.
pub async fn import_instance_config_if_absent(
    store: &LibraryStore,
    actor: &ConfigActor,
    instance_id: &PluginInstanceId,
    schema: &SettingsSchema,
    body: &PluginInstanceConfigV1,
    operation_id: &str,
) -> Result<InstanceConfigDocument> {
    let key = DocumentKey::plugin_instance(instance_id.as_str());
    if let Some(existing) = load_document(store, &key).await? {
        return parse_instance_config(existing);
    }
    body.validate(schema)?;
    let json = body.to_json()?;
    let stored = import_if_absent(
        store,
        actor,
        &key,
        PLUGIN_INSTANCE_CONFIG_SCHEMA_VERSION,
        &json,
        operation_id,
    )
    .await?;
    parse_instance_config(stored)
}

/// Outcome of [`replace_instance_config`].
#[derive(Debug, Clone, PartialEq)]
pub enum InstanceConfigReplace {
    /// The new document is committed.
    Applied(InstanceConfigDocument),
    /// `expected_revision` was not current. No audit row was written.
    Conflict {
        /// Revision currently stored.
        current_revision: i64,
    },
    /// This operation id already committed at `revision`.
    Replayed {
        /// Revision of the original commit.
        revision: i64,
    },
}

/// Replaces the instance document when `expected_revision` is current.
///
/// # Errors
///
/// Returns an error when validation, authorization, or the compare-and-swap fails.
pub async fn replace_instance_config(
    store: &LibraryStore,
    actor: &ConfigActor,
    instance_id: &PluginInstanceId,
    schema: &SettingsSchema,
    expected_revision: i64,
    body: &PluginInstanceConfigV1,
    operation_id: &str,
) -> Result<InstanceConfigReplace> {
    write_instance_config(
        store,
        actor,
        InstanceConfigWrite {
            instance_id,
            schema,
            expected_revision,
            body,
            operation_id,
        },
        &[],
    )
    .await
}

/// One replacement of an instance document.
#[derive(Debug, Clone, Copy)]
pub struct InstanceConfigWrite<'a> {
    /// Instance whose document is replaced.
    pub instance_id: &'a PluginInstanceId,
    /// Settings the plugin declares; the body must fit them.
    pub schema: &'a SettingsSchema,
    /// Revision the caller read; the write is a conflict unless it is still
    /// current.
    pub expected_revision: i64,
    /// New document.
    pub body: &'a PluginInstanceConfigV1,
    /// Idempotency key of the write.
    pub operation_id: &'a str,
}

/// Plaintext of one secret to seal with an instance document.
#[derive(Clone, Copy)]
pub struct InstanceSecretValue<'a> {
    /// Name of the sealed row, as a secret ref of the document names it.
    pub name: &'a str,
    /// The value: 1 to [`MAX_INSTANCE_SECRET_BYTES`] bytes.
    pub plaintext: &'a str,
}

impl std::fmt::Debug for InstanceSecretValue<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstanceSecretValue")
            .field("name", &self.name)
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

/// Replaces the instance document when its expected revision is current, and
/// seals its new secret values in the same atomic write.
///
/// The new revision is what restarts a running plugin, so a plugin that
/// starts on it always reads the new values. A conflict, a refused value or
/// a failed write changes neither the document nor a stored secret.
///
/// # Arguments
///
/// * `plugin_key` - Canonical key of the instance's plugin, which the sealed
///   rows are bound to.
/// * `secrets` - Values to seal. Each name must be one a secret ref of the
///   document uses.
///
/// # Errors
///
/// As [`replace_instance_config`], and when a value is empty or too large,
/// has no ref in the document, or cannot be sealed, or when the values are
/// too large together for one database request.
pub async fn replace_instance_config_and_secrets(
    store: &LibraryStore,
    actor: &ConfigActor,
    plugin_key: &str,
    write: InstanceConfigWrite<'_>,
    secrets: &[InstanceSecretValue<'_>],
) -> Result<InstanceConfigReplace> {
    let mut records = Vec::with_capacity(secrets.len());
    for secret in secrets {
        if !write.body.secret_refs.iter().any(|r| r.name == secret.name) {
            return Err(invalid(&format!(
                "secret `{}` is not named by the document",
                secret.name
            )));
        }
        records.push(sealed_instance_secret(
            write.instance_id,
            plugin_key,
            secret.name,
            secret.plaintext,
        )?);
    }
    write_instance_config(store, actor, write, &records).await
}

/// Validates and writes one instance document with its sealed secrets.
///
/// # Errors
///
/// Returns an error when validation, authorization, or the compare-and-swap fails.
async fn write_instance_config(
    store: &LibraryStore,
    actor: &ConfigActor,
    write: InstanceConfigWrite<'_>,
    secrets: &[EncryptedSecretRecord],
) -> Result<InstanceConfigReplace> {
    write.body.validate(write.schema)?;
    let json = write.body.to_json()?;
    match apply_document_replacement(
        store,
        actor,
        DocumentReplacement {
            key: &DocumentKey::plugin_instance(write.instance_id.as_str()),
            schema_version: PLUGIN_INSTANCE_CONFIG_SCHEMA_VERSION,
            expected_revision: write.expected_revision,
            document_json: &json,
            secrets,
            operation_id: write.operation_id,
        },
    )
    .await?
    {
        ReplaceOutcome::Applied(stored) => Ok(InstanceConfigReplace::Applied(
            parse_instance_config(stored)?,
        )),
        ReplaceOutcome::Conflict { current_revision } => {
            Ok(InstanceConfigReplace::Conflict { current_revision })
        }
        ReplaceOutcome::Replayed { revision } => Ok(InstanceConfigReplace::Replayed { revision }),
    }
}

/// One instance document rewritten to fit the pinned schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedInstanceConfig {
    /// Instance whose document changed.
    pub instance_id: String,
    /// Keys dropped from the document: settings the schema no longer
    /// declares, declares as secrets, or whose value no longer fits the
    /// entry's kind; secret refs whose key is gone or now plain. Empty when
    /// only table rows were brought to the current columns.
    pub removed_keys: Vec<String>,
    /// Revision after the rewrite.
    pub revision: i64,
}

/// Rewrites every instance document of `plugin_key` to what `schema` still
/// accepts: settings whose key is gone, became a secret, or whose value no
/// longer fits (a type or enum change), and secret refs whose key is gone or
/// became plain, are dropped. Table rows are brought to the current columns
/// with [`bookclerk_plugin_abi::SettingSpec::normalize_value`]: cells of
/// removed columns are dropped and defaults of new columns written, which
/// changes the document without removing a key.
///
/// Enrollment runs this on every pass, so a document that lost a race or
/// was written under an earlier schema is repaired on the next restart
/// rather than staying invalid. A document that already fits is not
/// rewritten; defaults for new keys are not written (`CONFIG` resolution
/// applies them at spawn). One instance's failure (a compare-and-swap
/// conflict because another node wrote the document meanwhile, or an
/// unreadable row) is logged and skipped so the others are still handled.
///
/// # Errors
///
/// Returns an error when the instance list cannot be read.
pub async fn reconcile_instance_configs_to_schema(
    store: &LibraryStore,
    plugin_key: &str,
    schema: &SettingsSchema,
) -> Result<Vec<PrunedInstanceConfig>> {
    let mut pruned = Vec::new();
    for instance in list_plugin_instances_for_key(store, plugin_key).await? {
        let doc = match load_stored(store, &instance.id).await {
            Ok(Some(stored)) => match parse_instance_config(stored) {
                Ok(doc) => doc,
                Err(err) => {
                    tracing::warn!(
                        plugin_instance_id = %instance.id,
                        error = %err,
                        "instance document is unreadable; not reconciled"
                    );
                    continue;
                }
            },
            Ok(None) => continue,
            Err(err) => {
                tracing::warn!(
                    plugin_instance_id = %instance.id,
                    error = %err,
                    "instance document read failed; not reconciled"
                );
                continue;
            }
        };
        let (body, removed) = prune_body(&doc.body, schema);
        if removed.is_empty() && body == doc.body {
            continue;
        }
        let operation_id = format!("schema-prune-{}-r{}", instance.id, doc.revision);
        match replace_instance_config(
            store,
            &ConfigActor::Bootstrap,
            &instance.id,
            schema,
            doc.revision,
            &body,
            &operation_id,
        )
        .await
        {
            Ok(InstanceConfigReplace::Applied(applied)) => pruned.push(PrunedInstanceConfig {
                instance_id: instance.id.as_str().to_string(),
                removed_keys: removed,
                revision: applied.revision,
            }),
            Ok(InstanceConfigReplace::Replayed { revision }) => {
                pruned.push(PrunedInstanceConfig {
                    instance_id: instance.id.as_str().to_string(),
                    removed_keys: removed,
                    revision,
                });
            }
            Ok(InstanceConfigReplace::Conflict { current_revision }) => tracing::info!(
                plugin_instance_id = %instance.id,
                current_revision,
                "instance document changed concurrently; reconciled on the next pass"
            ),
            Err(err) => tracing::warn!(
                plugin_instance_id = %instance.id,
                error = %err,
                "instance document reconcile failed; retried on the next pass"
            ),
        }
    }
    Ok(pruned)
}

/// The document with everything `schema` rejects removed and table rows
/// normalized to the current columns, and the keys that were removed.
fn prune_body(
    body: &PluginInstanceConfigV1,
    schema: &SettingsSchema,
) -> (PluginInstanceConfigV1, Vec<String>) {
    let mut body = body.clone();
    let mut removed = Vec::new();
    body.settings.retain(|key, value| {
        let normalized = schema.get(key).and_then(|spec| {
            if spec.is_secret() {
                return None;
            }
            let json = spec.normalize_value(&serde_json::to_value(&*value).ok()?);
            spec.check_value(&json).ok()?;
            serde_json::from_value::<SettingValue>(json).ok()
        });
        match normalized {
            Some(normalized) => {
                *value = normalized;
                true
            }
            None => {
                removed.push(key.clone());
                false
            }
        }
    });
    body.secret_refs.retain(|secret_ref| {
        let keep = schema.check_secret_key(&secret_ref.key).is_ok();
        if !keep {
            removed.push(secret_ref.key.clone());
        }
        keep
    });
    (body, removed)
}

/// Whether the plugin-instance config grant includes `config` or `secrets`.
///
/// Resolved from the plugin key's grant before this function runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceBindingGrant {
    /// Grant includes the `config` binding.
    pub config: bool,
    /// Grant includes the `secrets` binding.
    pub secrets: bool,
}

/// `CONFIG` and `SECRETS` payloads for one instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInstanceBindings {
    /// Schema defaults merged with the document, as `application/json`.
    pub config: ExtensibleConfig,
    /// Granted secret values as `application/json`, or an empty payload.
    pub secrets: ExtensibleConfig,
    /// Document revision applied by this resolution.
    pub config_revision: i64,
    /// Document keys left out of `config`: ones the schema no longer
    /// declares, and ones whose stored value no longer fits the entry's kind
    /// (the default applied instead).
    pub dropped_keys: Vec<String>,
}

/// Resolves `CONFIG` and `SECRETS` for `instance_id` against `schema`.
///
/// `CONFIG` is the schema's defaults overlaid with the document's settings.
/// Keys the schema does not declare, and values that no longer fit their
/// entry, are dropped and reported; a required key with neither a usable
/// value nor a default fails, as does a required secret with no ref. A
/// missing document, a dangling secret ref, a secret that fails to unseal, a
/// missing `config` grant for a plugin that declares settings, or secret refs
/// without a `secrets` grant fails resolution. An empty ref list with no
/// `secrets` grant yields the empty secrets payload.
///
/// # Errors
///
/// Returns an error when the document or a secret ref cannot be resolved.
pub async fn resolve_instance_bindings(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
    grant: &InstanceBindingGrant,
    schema: &SettingsSchema,
) -> Result<ResolvedInstanceBindings> {
    resolve_instance_bindings_with(store, instance_id, grant, schema, RequiredSettings::Enforce)
        .await
}

/// Whether [`resolve_instance_bindings_with`] insists on required settings
/// and secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequiredSettings {
    /// A missing required setting or secret fails resolution: the guest is
    /// opened to serve.
    Enforce,
    /// Missing required settings and secrets are left out: the guest is
    /// opened for guided setup (`Invocation.purpose = provision`), which
    /// is what fills them in.
    Relax,
}

/// [`resolve_instance_bindings`], optionally without the required-setting
/// checks.
///
/// # Errors
///
/// As [`resolve_instance_bindings`], less the missing-required errors when
/// `required` is [`RequiredSettings::Relax`].
pub async fn resolve_instance_bindings_with(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
    grant: &InstanceBindingGrant,
    schema: &SettingsSchema,
    required: RequiredSettings,
) -> Result<ResolvedInstanceBindings> {
    let instance = load_plugin_instance(store, instance_id)
        .await?
        .ok_or_else(|| LibraryError::not_found(EntityKind::PluginInstance, instance_id))?;
    let document = load_instance_config(store, instance_id).await?;
    // A plugin that declares no non-secret settings needs no `[vars]`
    // binding: it spawns with an empty `CONFIG`. One that declares some
    // cannot receive them without the grant.
    let declares_config = schema.config_entries().next().is_some();
    if !grant.config && declares_config {
        return Err(invalid(
            "plugin grant lacks config; instance deployment cannot spawn",
        ));
    }
    let settings: BTreeMap<String, Value> = document
        .body
        .settings
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap_or(Value::Null)))
        .collect();
    let effective = schema.effective_config(&settings);
    if required == RequiredSettings::Enforce && !effective.missing.is_empty() {
        return Err(invalid(&format!(
            "required settings are not set: {}",
            effective.missing.join(", ")
        )));
    }
    let secrets = resolve_secrets(
        store,
        &instance,
        &document.body,
        grant.secrets,
        schema,
        required,
    )
    .await?;
    let object: serde_json::Map<String, Value> = if grant.config {
        effective.config.into_iter().collect()
    } else {
        serde_json::Map::new()
    };
    let config = ExtensibleConfig::json(&Value::Object(object));
    let mut dropped_keys = effective.dropped;
    dropped_keys.extend(effective.invalid);
    Ok(ResolvedInstanceBindings {
        config,
        secrets,
        config_revision: document.revision,
        dropped_keys,
    })
}

/// Seals and stores one instance secret, leaving the document as it is.
///
/// A plugin that runs already keeps the value it started with, because the
/// document's revision does not move. To set or change a value, use
/// [`replace_instance_config_and_secrets`].
///
/// The plaintext is not written to `configuration_documents` or `configuration_audit`.
///
/// # Errors
///
/// Returns an error when the value is empty, is longer than
/// [`MAX_INSTANCE_SECRET_BYTES`] or escapes to more than twice that as JSON,
/// or when the seal fails.
pub async fn seal_instance_secret(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
    plugin_key: &str,
    name: &str,
    plaintext: &str,
) -> Result<()> {
    let record = sealed_instance_secret(instance_id, plugin_key, name, plaintext)?;
    upsert_secret(store.db(), &record).await
}

/// Checks one secret value and seals it as the row `name` of an instance.
///
/// # Errors
///
/// Returns an error when the value is empty, is longer than
/// [`MAX_INSTANCE_SECRET_BYTES`] or escapes to more than twice that as JSON,
/// or when the seal fails.
fn sealed_instance_secret(
    instance_id: &PluginInstanceId,
    plugin_key: &str,
    name: &str,
    plaintext: &str,
) -> Result<EncryptedSecretRecord> {
    validate_key(name, "secret name")?;
    if plaintext.is_empty() || plaintext.len() > MAX_INSTANCE_SECRET_BYTES {
        return Err(invalid("secret value must be 1 to 16384 bytes"));
    }
    if Value::from(plaintext).to_string().len() > 2 * MAX_INSTANCE_SECRET_BYTES {
        return Err(invalid("secret value has too many control characters"));
    }
    let record = build_sealed_record(
        plaintext.as_bytes(),
        secret_kind::PLUGIN_INSTANCE,
        plugin_key,
        secret_account_type::PLUGIN_INSTANCE,
        instance_id.as_str(),
        name,
    )?;
    debug_assert_eq!(record.format, FORMAT_SEALED_V2);
    Ok(record)
}

/// Unseals secret refs into the `SECRETS` object.
///
/// # Errors
///
/// Returns an error when a ref is missing, cannot be unsealed, or the grant
/// lacks `secrets` while refs are present.
async fn resolve_secrets(
    store: &LibraryStore,
    instance: &super::instances::PluginInstance,
    body: &PluginInstanceConfigV1,
    grant_secrets: bool,
    schema: &SettingsSchema,
    required: RequiredSettings,
) -> Result<ExtensibleConfig> {
    let refs: Vec<&InstanceSecretRefV1> = body
        .secret_refs
        .iter()
        .filter(|r| schema.check_secret_key(&r.key).is_ok())
        .collect();
    let missing: Vec<&str> = schema
        .required_secret_keys()
        .filter(|key| !refs.iter().any(|r| r.key == *key))
        .collect();
    if required == RequiredSettings::Enforce && !missing.is_empty() {
        return Err(invalid(&format!(
            "required secrets are not set: {}",
            missing.join(", ")
        )));
    }
    let generated: Vec<&str> = schema.generated_secret_keys().collect();
    if refs.is_empty() && generated.is_empty() {
        return Ok(ExtensibleConfig::default());
    }
    if !grant_secrets {
        return Err(invalid(
            "plugin grant lacks secrets; instance deployment cannot spawn",
        ));
    }
    let mut object = serde_json::Map::new();
    for secret_ref in refs {
        let row = instance_secret_row(store, instance, &secret_ref.name)
            .await?
            .ok_or_else(|| {
                invalid(&format!(
                    "secret ref `{}` has no encrypted_secrets row",
                    secret_ref.name
                ))
            })?;
        let text = open_instance_secret(&row, &secret_ref.name)?;
        object.insert(secret_ref.key.clone(), Value::String(text));
    }
    for key in generated {
        let text = generated_secret(store, instance, key).await?;
        object.insert(key.to_string(), Value::String(text));
    }
    Ok(ExtensibleConfig::json(&Value::Object(object)))
}

/// The sealed row of one of `instance`'s secrets.
///
/// # Errors
///
/// Returns an error when the read fails.
async fn instance_secret_row(
    store: &LibraryStore,
    instance: &super::instances::PluginInstance,
    name: &str,
) -> Result<Option<EncryptedSecretRecord>> {
    get_secret(
        store.db(),
        secret_kind::PLUGIN_INSTANCE,
        Some(instance.plugin_key.as_str()),
        secret_account_type::PLUGIN_INSTANCE,
        Some(instance.id.as_str()),
        name,
    )
    .await
}

/// Unseals a plugin instance's secret and registers it with redaction.
///
/// # Errors
///
/// Returns an error naming the secret when it does not unseal or is not
/// UTF-8.
fn open_instance_secret(row: &EncryptedSecretRecord, name: &str) -> Result<String> {
    let plaintext = unseal_secret(row).map_err(|_| {
        invalid(&format!(
            "secret ref `{name}` could not be unsealed; set it again"
        ))
    })?;
    let text = String::from_utf8(plaintext)
        .map_err(|_| invalid(&format!("secret ref `{name}` is not UTF-8")))?;
    bookclerk_config::register_secret(&text);
    Ok(text)
}

/// The sealed name of the secret the library makes for `key`: one no
/// operator's secret has, so a value somebody set for the key while it was an
/// ordinary secret is never taken for the library's own.
fn generated_name(key: &str) -> String {
    format!("generated:{key}")
}

/// The secret the library makes for `key`
/// ([`bookclerk_plugin_abi::SettingSpec::generated`]), made and sealed the
/// first time it is needed.
///
/// Two computers may need it first at the same moment. Only one of the two
/// is stored, and both answer that one, so a plugin never works with a key
/// that is not kept.
///
/// # Errors
///
/// Returns an error when the secret cannot be sealed, stored or read, or was
/// cleared again meanwhile. One that does not unseal is an error too, never
/// replaced: whoever knows the plugin by it would not know the new one.
async fn generated_secret(
    store: &LibraryStore,
    instance: &super::instances::PluginInstance,
    key: &str,
) -> Result<String> {
    let name = generated_name(key);
    if let Some(row) = instance_secret_row(store, instance, &name).await? {
        return open_instance_secret(&row, &name);
    }
    let mut random = zeroize::Zeroizing::new([0_u8; GENERATED_SECRET_BYTES]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        random.as_mut_slice(),
    );
    let text = zeroize::Zeroizing::new(URL_SAFE_NO_PAD.encode(random.as_slice()));
    bookclerk_config::register_secret(&text);
    let record = build_sealed_record(
        text.as_bytes(),
        secret_kind::PLUGIN_INSTANCE,
        &instance.plugin_key,
        secret_account_type::PLUGIN_INSTANCE,
        instance.id.as_str(),
        &name,
    )?;
    insert_secret_if_absent(store.db(), &record).await?;
    let row = instance_secret_row(store, instance, &name)
        .await?
        .ok_or_else(|| invalid(&format!("secret `{key}` was cleared; try again")))?;
    open_instance_secret(&row, &name)
}

/// Forgets the secret the library made for `key`, so that it makes a new one
/// when the plugin next starts. A running plugin keeps the old one until
/// then.
///
/// # Errors
///
/// Returns an error when `schema` declares no such secret, or the delete
/// fails.
pub async fn clear_generated_secret(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
    plugin_key: &str,
    schema: &SettingsSchema,
    key: &str,
) -> Result<()> {
    if !schema.generated_secret_keys().any(|made| made == key) {
        return Err(invalid(&format!(
            "`{key}` is not a secret the library makes"
        )));
    }
    delete_secret(
        store.db(),
        secret_kind::PLUGIN_INSTANCE,
        Some(plugin_key),
        secret_account_type::PLUGIN_INSTANCE,
        Some(instance_id.as_str()),
        &generated_name(key),
    )
    .await
}

/// Reads the raw row.
///
/// # Errors
///
/// Returns an error when the read fails.
async fn load_stored(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
) -> Result<Option<StoredDocument>> {
    load_document(store, &DocumentKey::plugin_instance(instance_id.as_str())).await
}

/// Parses schema 1. An unknown schema version fails closed.
fn parse_instance_config(stored: StoredDocument) -> Result<InstanceConfigDocument> {
    if stored.schema_version != PLUGIN_INSTANCE_CONFIG_SCHEMA_VERSION {
        return Err(super::documents::unsupported(
            super::documents::PLUGIN_INSTANCE_CONFIG_NAMESPACE,
            stored.schema_version,
        ));
    }
    let body: PluginInstanceConfigV1 = serde_json::from_str(&stored.document_json)
        .map_err(|err| invalid(&format!("decode failed: {err}")))?;
    body.validate_shape()?;
    Ok(InstanceConfigDocument {
        body,
        revision: stored.revision,
        schema_version: stored.schema_version,
        instance_id: stored.key.scope_id,
    })
}

/// Setting and secret-ref keys use the schema-1 grammar.
fn validate_key(key: &str, label: &str) -> Result<()> {
    if !is_valid_setting_key(key) {
        return Err(invalid(&format!(
            "{label} key must match ^[a-z][a-z0-9_]{{0,63}}$"
        )));
    }
    Ok(())
}

/// Scalars, or rows of scalars. Non-finite numbers are rejected, as are
/// more than [`MAX_TABLE_ROWS`] rows or more than [`MAX_TABLE_COLUMNS`]
/// cells in a row.
fn validate_setting_value(value: &SettingValue) -> Result<()> {
    match value {
        SettingValue::Bool(_) => Ok(()),
        SettingValue::String(text) => validate_setting_text(text),
        SettingValue::Number(number) => validate_setting_number(number),
        SettingValue::Rows(rows) => {
            if rows.len() > MAX_TABLE_ROWS {
                return Err(invalid("table settings may hold at most 64 rows"));
            }
            for row in rows {
                if row.len() > MAX_TABLE_COLUMNS {
                    return Err(invalid("table rows may hold at most 16 cells"));
                }
                for (column, cell) in row {
                    validate_key(column, "table column")?;
                    match cell {
                        SettingCell::Bool(_) => {}
                        SettingCell::String(text) => validate_setting_text(text)?,
                        SettingCell::Number(number) => validate_setting_number(number)?,
                    }
                }
            }
            Ok(())
        }
    }
}

/// String settings and cells: at most 1024 bytes and no NUL.
fn validate_setting_text(text: &str) -> Result<()> {
    if text.len() > MAX_INSTANCE_SETTING_BYTES || text.contains('\u{0000}') {
        return Err(invalid("string settings must be at most 1024 bytes"));
    }
    Ok(())
}

/// Numeric settings and cells must be finite.
fn validate_setting_number(number: &serde_json::Number) -> Result<()> {
    match number.as_f64() {
        Some(value) if value.is_finite() => Ok(()),
        _ => Err(invalid("numeric settings must be finite")),
    }
}

/// Error for a plugin-instance document outside schema 1.
fn invalid(detail: &str) -> LibraryError {
    LibraryError::Invalid(format!("invalid configuration: {detail}"))
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use bookclerk_plugin_abi::{SettingKind, SettingSpec};

    /// A setting entry of `kind` with nothing else declared.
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

    /// Schema with one `mappings` table: a required `library` string, an
    /// optional `prefix` and a `watch` bool defaulting to true.
    fn schema() -> SettingsSchema {
        SettingsSchema::new(vec![SettingSpec {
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
            ],
            ..spec("mappings", SettingKind::Table)
        }])
    }

    fn row(cells: &[(&str, SettingCell)]) -> BTreeMap<String, SettingCell> {
        cells
            .iter()
            .map(|(key, cell)| ((*key).to_string(), cell.clone()))
            .collect()
    }

    #[test]
    fn rows_round_trip_as_json_records() {
        let value: SettingValue =
            serde_json::from_str(r#"[{"library":"a","watch":false},{"library":"b"}]"#).unwrap();
        let expected = SettingValue::Rows(vec![
            row(&[
                ("library", SettingCell::String("a".into())),
                ("watch", SettingCell::Bool(false)),
            ]),
            row(&[("library", SettingCell::String("b".into()))]),
        ]);
        assert_eq!(value, expected);
        assert_eq!(serde_json::to_value(&value).unwrap(), value.to_json());
        // A nested object is not a setting value.
        assert!(serde_json::from_str::<SettingValue>(r#"{"a":1}"#).is_err());
        assert!(serde_json::from_str::<SettingValue>(r#"[{"a":[1]}]"#).is_err());
    }

    #[test]
    fn shape_bounds_rows_and_cells() {
        let mut body = PluginInstanceConfigV1::empty();
        let one = row(&[("library", SettingCell::String("a".into()))]);
        body.settings.insert(
            "mappings".into(),
            SettingValue::Rows(vec![one.clone(); MAX_TABLE_ROWS]),
        );
        body.validate_shape().unwrap();
        body.validate(&schema()).unwrap();
        body.settings.insert(
            "mappings".into(),
            SettingValue::Rows(vec![one; MAX_TABLE_ROWS + 1]),
        );
        assert!(body.validate_shape().is_err());
        let wide = (0..=MAX_TABLE_COLUMNS)
            .map(|n| (format!("c{n}"), SettingCell::Bool(true)))
            .collect();
        body.settings
            .insert("mappings".into(), SettingValue::Rows(vec![wide]));
        assert!(body.validate_shape().is_err());
        let bad_key = row(&[("Bad", SettingCell::Bool(true))]);
        body.settings
            .insert("mappings".into(), SettingValue::Rows(vec![bad_key]));
        assert!(body.validate_shape().is_err());
        let long = row(&[(
            "library",
            SettingCell::String("x".repeat(MAX_INSTANCE_SETTING_BYTES + 1)),
        )]);
        body.settings
            .insert("mappings".into(), SettingValue::Rows(vec![long]));
        assert!(body.validate_shape().is_err());
    }

    #[test]
    fn table_text_parses_json_and_column_order_rows() {
        let schema = schema();
        assert_eq!(
            parse_setting_text(&schema, "mappings", r#"[{"library":"a"}]"#).unwrap(),
            SettingValue::Rows(vec![row(&[("library", SettingCell::String("a".into()))])])
        );
        assert_eq!(
            parse_setting_text(&schema, "mappings", r"main | kids\|teens/ | false").unwrap(),
            SettingValue::Rows(vec![row(&[
                ("library", SettingCell::String("main".into())),
                ("prefix", SettingCell::String("kids|teens/".into())),
                ("watch", SettingCell::Bool(false)),
            ])])
        );
        // An empty cell leaves the column out so its default applies.
        assert_eq!(
            parse_setting_text(&schema, "mappings", r"main||").unwrap(),
            SettingValue::Rows(vec![row(&[(
                "library",
                SettingCell::String("main".into())
            )])])
        );
        assert_eq!(
            parse_setting_text(&schema, "mappings", r"a\\b").unwrap(),
            SettingValue::Rows(vec![row(&[(
                "library",
                SettingCell::String(r"a\b".into())
            )])])
        );
        assert!(parse_setting_text(&schema, "mappings", "a|b|true|extra").is_err());
        assert!(parse_setting_text(&schema, "mappings", "a|b|maybe").is_err());
        assert!(parse_setting_text(&schema, "mappings", "|b").is_err());
        assert!(parse_setting_text(&schema, "mappings", "[1]").is_err());
        assert!(parse_setting_text(&schema, "mappings", "[{").is_err());
    }

    #[test]
    fn prune_normalizes_rows_to_current_columns() {
        let mut body = PluginInstanceConfigV1::empty();
        body.settings.insert(
            "mappings".into(),
            SettingValue::Rows(vec![row(&[
                ("library", SettingCell::String("a".into())),
                ("retired", SettingCell::Bool(true)),
            ])]),
        );
        let (pruned, removed) = prune_body(&body, &schema());
        assert!(removed.is_empty());
        assert_eq!(
            pruned.settings.get("mappings"),
            Some(&SettingValue::Rows(vec![row(&[
                ("library", SettingCell::String("a".into())),
                ("watch", SettingCell::Bool(true)),
            ])]))
        );
        pruned.validate(&schema()).unwrap();

        // Rows that still miss a required column are dropped with the key.
        body.settings.insert(
            "mappings".into(),
            SettingValue::Rows(vec![row(&[("prefix", SettingCell::String("x".into()))])]),
        );
        let (pruned, removed) = prune_body(&body, &schema());
        assert_eq!(removed, vec!["mappings".to_string()]);
        assert!(pruned.settings.is_empty());
    }
}
