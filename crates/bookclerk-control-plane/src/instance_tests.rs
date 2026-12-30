//! Plugin instance identity, configuration, and deployment tests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait, TransactionTrait};
use uuid::Uuid;

use super::*;
use crate::entities::{configuration_audit, configuration_documents};
use crate::master_key::master_key_test_lock_async;
use crate::store::LibraryStore;

async fn file_store(path: &std::path::Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open(path)
        .await
        .expect("open sqlite file");
    crate::apply_host_schema(&db).await.expect("schema");
    LibraryStore::from_connection(db)
}

fn operator() -> ConfigActor {
    ConfigActor::Operator {
        id: "operator".into(),
    }
}

fn mode_device() -> PluginInstanceConfigV1 {
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("mode".into(), SettingValue::String("device".into()));
    PluginInstanceConfigV1 {
        settings,
        secret_refs: Vec::new(),
    }
}

/// Schema the fixture plugin declares: `mode` enum, `retries` integer with a
/// default, and a `token` secret.
fn fixture_schema() -> bookclerk_plugin_abi::SettingsSchema {
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingValueSpec, SettingsSchema};
    let spec = |key: &str, kind: SettingKind| SettingSpec {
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
    };
    SettingsSchema::new(vec![
        SettingSpec {
            values: ["device", "zip", "web"]
                .into_iter()
                .map(|id| SettingValueSpec {
                    id: id.into(),
                    label: String::new(),
                })
                .collect(),
            ..spec("mode", SettingKind::Enum)
        },
        SettingSpec {
            default: Some(serde_json::json!(2)),
            ..spec("retries", SettingKind::Integer)
        },
        spec("token", SettingKind::Secret),
    ])
}

async fn bootstrap(store: &LibraryStore, files: &std::path::Path) -> ControlPlaneSession {
    let scratch = files.join("cache");
    bootstrap_control_plane(
        store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap")
}

#[tokio::test]
async fn plugin_instance_ids_are_stable_uuids_independent_of_key() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let session = bootstrap(&store, dir.path()).await;
    let key = "platform:bookclerk/fixture";
    let alias = "fixture";
    let first = create_plugin_instance(&store, &operator(), key, "")
        .await
        .expect("first");
    let second = create_plugin_instance(&store, &operator(), key, "")
        .await
        .expect("second");
    assert_ne!(first.id, second.id);
    for id in [&first.id, &second.id] {
        assert!(Uuid::parse_str(id.as_str()).is_ok());
        assert_ne!(id.as_str(), key);
        assert_ne!(id.as_str(), alias);
        assert_ne!(id.as_str(), session.node.node_id);
        assert!(
            !id.as_str().contains(':'),
            "a plugin key has a scheme; the instance id does not"
        );
    }
    let reloaded = load_plugin_instance(&store, &first.id)
        .await
        .expect("reload")
        .expect("row");
    assert_eq!(reloaded.id, first.id);
    assert_eq!(reloaded.plugin_key, key);

    let ensured = ensure_plugin_instance(&store, &ConfigActor::Bootstrap, key)
        .await
        .expect("ensure");
    let again = ensure_plugin_instance(&store, &ConfigActor::Bootstrap, key)
        .await
        .expect("ensure again");
    assert_eq!(ensured.id, again.id);
    assert_eq!(ensured.id, first.id);

    let race_key = "platform:bookclerk/enrollment-race";
    let (left, right) = tokio::join!(
        ensure_plugin_instance(&store, &ConfigActor::Bootstrap, race_key),
        ensure_plugin_instance(&store, &ConfigActor::Bootstrap, race_key),
    );
    let left = left.expect("left enrollment");
    let right = right.expect("right enrollment");
    assert_eq!(left.id, right.id);
    let explicit = create_plugin_instance(&store, &operator(), race_key, "")
        .await
        .expect("explicit same-key instance");
    assert_ne!(explicit.id, left.id);
    let enrolled = ensure_plugin_instance(&store, &ConfigActor::Bootstrap, race_key)
        .await
        .expect("enrolled default");
    assert_eq!(enrolled.id, left.id);
    let listed = list_plugin_instances_for_key(&store, race_key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 2);
}

#[tokio::test]
async fn ensure_shares_one_id_across_two_sqlite_connections() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    drop(file_store(&path).await);
    let left_store = file_store(&path).await;
    let right_store = file_store(&path).await;
    let holder = file_store(&path).await;
    // A second native connection holds the file lock the test contends on.
    #[allow(clippy::disallowed_methods)]
    let txn = holder.db().begin().await.expect("hold the file lock");
    txn.execute_unprepared("CREATE TABLE IF NOT EXISTS enrollment_hold (id INTEGER PRIMARY KEY)")
        .await
        .expect("write while holding the lock");
    let key = "platform:bookclerk/cross-connection";
    let left_task = bookclerk_config::task::spawn(async move {
        ensure_plugin_instance(&left_store, &ConfigActor::Bootstrap, key).await
    });
    let right_task = bookclerk_config::task::spawn(async move {
        ensure_plugin_instance(&right_store, &ConfigActor::Bootstrap, key).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    txn.commit().await.expect("release the file lock");
    let left = left_task
        .await
        .expect("left task")
        .expect("left enrollment");
    let right = right_task
        .await
        .expect("right task")
        .expect("right enrollment");
    assert_eq!(left.id, right.id);

    let explicit = create_plugin_instance(&holder, &operator(), key, "")
        .await
        .expect("explicit same-key instance");
    assert_ne!(explicit.id, left.id);
    let enrolled = ensure_plugin_instance(&holder, &ConfigActor::Bootstrap, key)
        .await
        .expect("enrolled default");
    assert_eq!(enrolled.id, left.id);
    let listed = list_plugin_instances_for_key(&holder, key)
        .await
        .expect("list");
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|row| row.id == left.id));
    assert!(listed.iter().any(|row| row.id == explicit.id));
}

/// Applies a node batch on an open connection and never calls `BEGIN`.
struct OpenBatchExec {
    /// Same file the store already migrated.
    db: sea_orm::DatabaseConnection,
    /// How many batches enrollment sent.
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl crate::TypedAtomicExec for OpenBatchExec {
    async fn execute_typed(
        &self,
        envelope: bookclerk_db_exec::AdapterExecuteRequest,
    ) -> std::result::Result<bookclerk_plugin_abi::ExecuteReply, bookclerk_plugin_abi::PluginError>
    {
        self.calls.fetch_add(1, Ordering::SeqCst);
        bookclerk_db_exec::execute_typed_on_open_connection(
            &self.db,
            &envelope,
            bookclerk_db_exec::ExecCaps::from(8u32),
            bookclerk_db_exec::AtomicSession::from_deadline(None),
        )
        .await
        .map_err(|err| bookclerk_plugin_abi::PluginError::unavailable(err.to_string()))
    }
}

#[tokio::test]
async fn ensure_uses_a_host_batch_when_begin_is_rejected() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let store = file_store(&path).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let db = store.db().clone();
    let store = store.with_typed_exec(Arc::new(OpenBatchExec {
        db,
        calls: calls.clone(),
    }));
    crate::inject_begin_failures(8);
    let key = "platform:bookclerk/d1-batch";
    let enrolled = ensure_plugin_instance(&store, &ConfigActor::Bootstrap, key)
        .await
        .expect("batch enrollment");
    assert!(calls.load(Ordering::SeqCst) >= 1);
    let again = ensure_plugin_instance(&store, &ConfigActor::Bootstrap, key)
        .await
        .expect("second enrollment");
    assert_eq!(again.id, enrolled.id);
    assert_eq!(
        list_plugin_instances_for_key(&store, key)
            .await
            .expect("list")
            .len(),
        1
    );
}

#[tokio::test]
async fn a_secret_may_hold_a_small_key_file_and_no_more() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .expect("instance");
    const MAX: usize = crate::MAX_INSTANCE_SECRET_BYTES;
    for (character, len, stored) in [
        ("k", 0, false),
        ("k", MAX, true),
        ("k", MAX + 1, false),
        // Two bytes each as JSON, and the quotes around them.
        ("\n", MAX - 1, true),
        ("\n", MAX, false),
        // Six bytes each as JSON.
        ("\u{1}", 1024, true),
        ("\u{1}", MAX, false),
    ] {
        let sealed = seal_instance_secret(
            &store,
            &instance.id,
            &instance.plugin_key,
            "key_file",
            &character.repeat(len),
        )
        .await;
        assert_eq!(sealed.is_ok(), stored, "{len} of {character:?}");
    }
}

#[tokio::test]
async fn a_refused_instance_write_keeps_the_secret_it_would_have_replaced() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    assert_refused_writes_keep_the_secret(store, dir.path()).await;
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_refused_instance_write_keeps_the_secret() {
    use super::tests::{postgres_stores, postgres_tests_enabled};
    if !postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _peer) = postgres_stores().await;
    assert_refused_writes_keep_the_secret(store, dir.path()).await;
}

/// Seals a value with its document, then checks that refused writes keep it
/// and that the next applied one replaces it.
async fn assert_refused_writes_keep_the_secret(store: LibraryStore, files: &std::path::Path) {
    let _session = bootstrap(&store, files).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .expect("instance");
    let (actor, schema) = (operator(), fixture_schema());
    let mut body = PluginInstanceConfigV1::empty();
    set_secret_ref(&mut body, "token");
    let imported = import_instance_config_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &schema,
        &body,
        "import-refused-write",
    )
    .await
    .expect("import");
    let write = |expected_revision, operation_id, name, plaintext| {
        let (store, actor, instance, schema, body) = (&store, &actor, &instance, &schema, &body);
        async move {
            replace_instance_config_and_secrets(
                store,
                actor,
                &instance.plugin_key,
                InstanceConfigWrite {
                    instance_id: &instance.id,
                    schema,
                    expected_revision,
                    body,
                    operation_id,
                },
                &[InstanceSecretValue { name, plaintext }],
            )
            .await
        }
    };
    let stored = || async {
        let record = crate::secrets::get_secret(
            store.db(),
            crate::secrets::secret_kind::PLUGIN_INSTANCE,
            Some(&instance.plugin_key),
            crate::secrets::secret_account_type::PLUGIN_INSTANCE,
            Some(instance.id.as_str()),
            "token",
        )
        .await
        .unwrap()
        .expect("sealed");
        String::from_utf8(crate::secrets::unseal_secret(&record).unwrap()).unwrap()
    };
    let first = write(imported.revision, "op-1", "token", "first").await;
    let InstanceConfigReplace::Applied(doc) = first.unwrap() else {
        panic!("the first value is applied");
    };
    assert_eq!(stored().await, "first");

    let stale = write(imported.revision, "op-2", "token", "stale").await;
    assert_eq!(
        stale.unwrap(),
        InstanceConfigReplace::Conflict {
            current_revision: doc.revision
        }
    );
    // An empty value, and a row no ref of the document names.
    assert!(write(doc.revision, "op-3", "token", "").await.is_err());
    assert!(write(doc.revision, "op-4", "other", "x").await.is_err());
    assert_eq!(stored().await, "first");
    let current = load_instance_config(&store, &instance.id).await.unwrap();
    assert_eq!(current.revision, doc.revision);

    // The unsealed value kept in memory goes with the row it came from.
    let second = write(doc.revision, "op-5", "token", "second").await;
    assert!(matches!(second, Ok(InstanceConfigReplace::Applied(_))));
    assert_eq!(stored().await, "second");
    let shown = format!(
        "{:?}",
        InstanceSecretValue {
            name: "token",
            plaintext: "second"
        }
    );
    assert!(!shown.contains("second"), "{shown}");
}

#[tokio::test]
async fn instance_config_cas_keeps_secret_values_out_of_the_document() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .expect("instance");
    let secret = "s3cret-value-should-not-leak";
    seal_instance_secret(
        &store,
        &instance.id,
        &instance.plugin_key,
        "device_token",
        secret,
    )
    .await
    .expect("seal");
    let mut body = PluginInstanceConfigV1::empty();
    body.secret_refs.push(InstanceSecretRefV1 {
        key: "token".into(),
        name: "device_token".into(),
    });
    body.settings
        .insert("mode".into(), SettingValue::String("device".into()));
    let imported = import_instance_config_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &fixture_schema(),
        &body,
        "import-instance-config",
    )
    .await
    .expect("import");
    let stored = configuration_documents::Entity::find_by_id((
        PLUGIN_INSTANCE_SCOPE_TYPE.to_string(),
        instance.id.as_str().to_string(),
        PLUGIN_INSTANCE_CONFIG_NAMESPACE.to_string(),
    ))
    .one(store.db())
    .await
    .unwrap()
    .unwrap();
    assert!(stored.document_json.contains("device_token"));
    assert!(!stored.document_json.contains(secret));
    let audits = configuration_audit::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    let audit_dump = format!("{audits:?}");
    assert!(!audit_dump.contains(secret));
    assert!(audit_dump.contains("config") || !audits.is_empty());

    let before = audit_count(&store, PLUGIN_INSTANCE_CONFIG_NAMESPACE)
        .await
        .unwrap();
    let stale = replace_instance_config(
        &store,
        &operator(),
        &instance.id,
        &fixture_schema(),
        imported.revision + 5,
        &body,
        "stale-instance-config",
    )
    .await
    .expect("stale");
    assert_eq!(
        stale,
        InstanceConfigReplace::Conflict {
            current_revision: imported.revision,
        }
    );
    let after = audit_count(&store, PLUGIN_INSTANCE_CONFIG_NAMESPACE)
        .await
        .unwrap();
    assert_eq!(before, after);

    let mut bumped = body.clone();
    bumped
        .settings
        .insert("mode".into(), SettingValue::String("zip".into()));
    let applied = replace_instance_config(
        &store,
        &operator(),
        &instance.id,
        &fixture_schema(),
        imported.revision,
        &bumped,
        "replace-instance-config",
    )
    .await
    .expect("replace");
    let InstanceConfigReplace::Applied(doc) = applied else {
        panic!("expected apply, got {applied:?}");
    };
    assert_eq!(doc.revision, imported.revision + 1);
    let replay = replace_instance_config(
        &store,
        &operator(),
        &instance.id,
        &fixture_schema(),
        imported.revision,
        &bumped,
        "replace-instance-config",
    )
    .await
    .expect("replay");
    assert_eq!(
        replay,
        InstanceConfigReplace::Replayed {
            revision: doc.revision,
        }
    );
    let still = load_instance_config(&store, &instance.id).await.unwrap();
    assert_eq!(still.revision, doc.revision);

    let mut other = bumped.clone();
    other
        .settings
        .insert("mode".into(), SettingValue::String("web".into()));
    let conflict = replace_instance_config(
        &store,
        &operator(),
        &instance.id,
        &fixture_schema(),
        imported.revision,
        &other,
        "replace-instance-config",
    )
    .await
    .expect_err("different body");
    assert!(conflict.to_string().contains("idempotency conflict"));
    let unchanged = load_instance_config(&store, &instance.id).await.unwrap();
    assert_eq!(unchanged.body.settings_json()["mode"], "zip");
    assert!(!unchanged.body.to_json().unwrap().contains(secret));
}

#[tokio::test]
async fn capability_fixtures_share_one_config_address() {
    let source = include_str!("instance_config.rs");
    let resolver = source
        .split("pub async fn resolve_instance_bindings")
        .nth(1)
        .expect("resolver");
    let resolver = resolver
        .split("pub async fn seal_instance_secret")
        .next()
        .unwrap();
    assert!(
        !resolver.contains("settings_table_for"),
        "resolver must not call settings_table_for"
    );
    assert!(
        !resolver.contains("primary_family"),
        "resolver must not call primary_family"
    );

    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let families = [
        "storefront",
        "remote_library",
        "storage",
        "database_adapter",
        "storefront_and_storage",
    ];
    let grant = InstanceBindingGrant {
        config: true,
        secrets: false,
    };
    let mut payloads = Vec::new();
    let mut dual_id = None;
    for (index, family) in families.iter().enumerate() {
        let instance = create_plugin_instance(
            &store,
            &operator(),
            &format!("platform:bookclerk/fixture-{family}"),
            "",
        )
        .await
        .expect("instance");
        let doc = import_instance_config_if_absent(
            &store,
            &ConfigActor::Bootstrap,
            &instance.id,
            &fixture_schema(),
            &mode_device(),
            &format!("import-fixture-{index}"),
        )
        .await
        .expect("import");
        assert_eq!(doc.instance_id, instance.id.as_str());
        let resolved = resolve_instance_bindings(&store, &instance.id, &grant, &fixture_schema())
            .await
            .expect("resolve");
        payloads.push(resolved.config.payload);
        if *family == "storefront_and_storage" {
            dual_id = Some(instance.id);
        }
    }
    let first = &payloads[0];
    assert!(payloads.iter().all(|payload| payload == first));
    let text = String::from_utf8(first.clone()).unwrap();
    assert!(text.contains("device"));
    let dual = dual_id.unwrap();
    let rows = configuration_documents::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    let dual_rows = rows
        .iter()
        .filter(|row| row.scope_type == PLUGIN_INSTANCE_SCOPE_TYPE && row.scope_id == dual.as_str())
        .count();
    assert_eq!(dual_rows, 1);
}

#[tokio::test]
async fn unknown_instance_schema_fails_read_and_write() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &fixture_schema(),
        &mode_device(),
        "import-schema",
    )
    .await
    .unwrap();
    let row = configuration_documents::Entity::find_by_id((
        PLUGIN_INSTANCE_SCOPE_TYPE.to_string(),
        instance.id.as_str().to_string(),
        PLUGIN_INSTANCE_CONFIG_NAMESPACE.to_string(),
    ))
    .one(store.db())
    .await
    .unwrap()
    .unwrap();
    let mut active: configuration_documents::ActiveModel = row.into();
    active.schema_version = Set(9);
    active.update(store.db()).await.unwrap();
    let read = load_instance_config(&store, &instance.id)
        .await
        .expect_err("read");
    assert!(read
        .to_string()
        .contains("unsupported configuration schema"));
    let write = replace_instance_config(
        &store,
        &operator(),
        &instance.id,
        &fixture_schema(),
        1,
        &mode_device(),
        "replace-unknown-schema",
    )
    .await
    .expect_err("write");
    assert!(write
        .to_string()
        .contains("unsupported configuration schema"));
}

#[tokio::test]
async fn documents_validate_against_the_pinned_schema_not_the_host() {
    let schema = fixture_schema();
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("mode".into(), SettingValue::String("device".into()));
    settings.insert("password".into(), SettingValue::String("nope".into()));
    let unknown = PluginInstanceConfigV1 {
        settings: settings.clone(),
        secret_refs: Vec::new(),
    };
    assert!(unknown.validate(&schema).is_err(), "undeclared key");
    settings.remove("password");
    settings.insert("token".into(), SettingValue::String("plain".into()));
    let plain_secret = PluginInstanceConfigV1 {
        settings: settings.clone(),
        secret_refs: Vec::new(),
    };
    assert!(
        plain_secret.validate(&schema).is_err(),
        "secret as plain value"
    );
    settings.remove("token");
    settings.insert("mode".into(), SettingValue::String("tape".into()));
    let bad_enum = PluginInstanceConfigV1 {
        settings: settings.clone(),
        secret_refs: Vec::new(),
    };
    assert!(bad_enum.validate(&schema).is_err(), "enum outside values");
    settings.insert("mode".into(), SettingValue::String("zip".into()));
    settings.insert("retries".into(), SettingValue::String("3".into()));
    let wrong_type = PluginInstanceConfigV1 {
        settings: settings.clone(),
        secret_refs: Vec::new(),
    };
    assert!(wrong_type.validate(&schema).is_err(), "string for integer");
    settings.insert("retries".into(), SettingValue::Number(3.into()));
    let ok = PluginInstanceConfigV1 {
        settings,
        secret_refs: vec![InstanceSecretRefV1 {
            key: "token".into(),
            name: "device_token".into(),
        }],
    };
    ok.validate(&schema)
        .expect("declared keys with fitting values");
    assert_eq!(
        parse_setting_text(&schema, "retries", "7").unwrap(),
        SettingValue::Number(7.into())
    );
    assert!(parse_setting_text(&schema, "token", "x").is_err());
    assert!(parse_setting_text(&schema, "mode", "tape").is_err());
}

#[tokio::test]
async fn resolve_merges_schema_defaults_and_drops_retired_keys() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .unwrap();
    let mut body = PluginInstanceConfigV1::empty();
    body.settings
        .insert("mode".into(), SettingValue::String("zip".into()));
    body.settings
        .insert("legacy".into(), SettingValue::Bool(true));
    let mut wide = fixture_schema();
    wide.settings.push(bookclerk_plugin_abi::SettingSpec {
        key: "legacy".into(),
        label: String::new(),
        kind: bookclerk_plugin_abi::SettingKind::Bool,
        values: Vec::new(),
        default: None,
        required: false,
        description: None,
        columns: Vec::new(),
        network: None,
        default_port: None,
        generated: false,
    });
    import_instance_config_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &wide,
        &body,
        "import-defaults",
    )
    .await
    .unwrap();
    // The current manifest no longer declares `legacy`; spawn drops it and
    // fills `retries` from the schema default.
    let grant = InstanceBindingGrant {
        config: true,
        secrets: false,
    };
    let resolved = resolve_instance_bindings(&store, &instance.id, &grant, &fixture_schema())
        .await
        .unwrap();
    let config = resolved.config.json_value().unwrap();
    assert_eq!(config["mode"], "zip");
    assert_eq!(config["retries"], 2);
    assert!(config.get("legacy").is_none());
    assert_eq!(resolved.dropped_keys, vec!["legacy".to_string()]);
}

#[tokio::test]
async fn foreign_node_deployment_is_not_listed_for_the_local_node() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .unwrap();
    let local = ensure_plugin_deployment(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let foreign_node = Uuid::new_v4().hyphenated().to_string();
    let foreign = ensure_plugin_deployment(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &foreign_node,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let visible = list_present_deployments_for_node(&store, &session.node.node_id)
        .await
        .unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].deployment_id, local.deployment_id);
    assert!(
        load_observation(&store, &foreign.deployment_id, &foreign_node)
            .await
            .unwrap()
            .is_none()
    );
    let again = ensure_plugin_deployment(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    assert_eq!(again.deployment_id, local.deployment_id);
    assert_eq!(again.revision, local.revision);
}

#[tokio::test]
async fn deployment_replace_conflicts_without_touching_observations() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &operator(),
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    upsert_observation(
        &store,
        &DeploymentObservation {
            deployment_id: deployment.deployment_id.clone(),
            node_id: session.node.node_id.clone(),
            incarnation: "inc-1".into(),
            status: DeploymentStatus::Healthy,
            detail: String::new(),
            applied_config_revision: Some(1),
            observed_at: "2026-01-01T00:00:00Z".into(),
        },
    )
    .await
    .unwrap();
    let stale = replace_plugin_deployment(
        &store,
        &operator(),
        &deployment.deployment_id,
        9,
        DesiredState::Present,
        "stale-deployment",
    )
    .await
    .unwrap();
    assert_eq!(
        stale,
        DeploymentReplace::Conflict {
            current_revision: 1,
        }
    );
    let applied = replace_plugin_deployment(
        &store,
        &operator(),
        &deployment.deployment_id,
        1,
        DesiredState::Present,
        "replace-deployment",
    )
    .await
    .unwrap();
    let DeploymentReplace::Applied(next) = applied else {
        panic!("expected apply");
    };
    assert_eq!(next.revision, 2);
    assert_eq!(next.desired, DesiredState::Present);
    let replay = replace_plugin_deployment(
        &store,
        &operator(),
        &deployment.deployment_id,
        1,
        DesiredState::Present,
        "replace-deployment",
    )
    .await
    .unwrap();
    assert_eq!(replay, DeploymentReplace::Replayed { revision: 2 });
    let observed = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(observed.status, DeploymentStatus::Healthy);
    assert_eq!(observed.applied_config_revision, Some(1));
}

/// Node-queue messages on `node`'s queue, oldest first.
async fn node_messages(store: &LibraryStore, node: &str) -> Vec<NodeMessage> {
    let mut rows = store
        .list_domain_events_for_queue(&node_queue_name(node), 100)
        .await
        .expect("queue rows");
    rows.reverse();
    rows.into_iter()
        .map(|row| {
            assert!(
                row.event_type.is_empty(),
                "node messages carry no event type"
            );
            assert!(row.source.is_empty(), "the node publishes them");
            serde_json::from_str(&row.payload).expect("node message body")
        })
        .collect()
}

#[tokio::test]
async fn deployment_and_document_writes_wake_nodes_through_their_queues() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let session = bootstrap(&store, dir.path()).await;
    let local = session.node.node_id.clone();
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &operator(),
        &instance.id,
        &local,
        DesiredState::Present,
    )
    .await
    .unwrap();
    // A second ensure of the same pair writes nothing and publishes nothing.
    ensure_plugin_deployment(
        &store,
        &operator(),
        &instance.id,
        &local,
        DesiredState::Present,
    )
    .await
    .unwrap();
    // A deployment for another node wakes that node, not this one.
    let foreign = ensure_plugin_deployment(
        &store,
        &operator(),
        &instance.id,
        "node-b",
        DesiredState::Present,
    )
    .await
    .unwrap();
    let absent = replace_plugin_deployment(
        &store,
        &operator(),
        &deployment.deployment_id,
        1,
        DesiredState::Absent,
        "set-absent",
    )
    .await
    .unwrap();
    assert!(
        matches!(absent, DeploymentReplace::Applied(_)),
        "{absent:?}"
    );
    // The replay of a committed write does not publish twice.
    replace_plugin_deployment(
        &store,
        &operator(),
        &deployment.deployment_id,
        1,
        DesiredState::Absent,
        "set-absent",
    )
    .await
    .unwrap();
    delete_plugin_deployment(&store, &operator(), &deployment.deployment_id)
        .await
        .unwrap();
    let changed = |desired: &str, revision: i64| NodeMessage::DeploymentChanged {
        deployment_id: deployment.deployment_id.clone(),
        plugin_instance_id: instance.id.as_str().to_string(),
        desired: desired.into(),
        revision,
    };
    assert_eq!(
        node_messages(&store, &local).await,
        vec![
            changed("present", 1),
            changed("absent", 2),
            changed("deleted", 0),
        ]
    );
    assert_eq!(
        node_messages(&store, "node-b").await,
        vec![NodeMessage::DeploymentChanged {
            deployment_id: foreign.deployment_id.clone(),
            plugin_instance_id: instance.id.as_str().to_string(),
            desired: DesiredState::Present.as_str().into(),
            revision: 1,
        }]
    );

    // A committed configuration write wakes every registered node.
    let applied = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &bookclerk_library_events(9),
        "events-wake",
    )
    .await
    .unwrap();
    let EventsReplace::Applied(doc) = applied else {
        panic!("events write applies: {applied:?}");
    };
    let config = node_messages(&store, &local).await;
    assert_eq!(
        config.last(),
        Some(&NodeMessage::ConfigurationChanged {
            scope_type: doc.scope_type.clone(),
            scope_id: doc.scope_id.clone(),
            namespace: doc.namespace.clone(),
            revision: doc.revision,
        })
    );
    // `node-b` has no `nodes` row, so it is not a registered node to wake.
    assert_eq!(node_messages(&store, "node-b").await.len(), 1);
}

fn bookclerk_library_events(retention: u64) -> EventsSettingsV1 {
    EventsSettingsV1 {
        retention_days: retention,
        dead_letter_retention_days: 30,
        concurrency: 1,
    }
}

#[test]
fn node_ids_are_queue_name_suffixes() {
    let uuid = "3f2b8c1e-7a4d-4e5f-9b0a-1c2d3e4f5a6b";
    assert_eq!(node_queue_name(uuid), format!("node.{uuid}"));
    assert!(super::is_valid_node_id(uuid));
    assert!(super::is_valid_node_id("node-b"));
    for bad in ["", "Node-A", "a node/with spaces", &"x".repeat(59)] {
        assert!(!super::is_valid_node_id(bad), "{bad}");
    }
    assert_eq!(node_consumer_id(uuid), format!("node:{uuid}"));
    assert!(is_node_consumer_id(&node_consumer_id(uuid)));
    assert!(!is_node_consumer_id("path:file:///tmp/a#echo"));
}

#[tokio::test]
async fn two_connections_observe_one_instance_document() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let files_a = tempfile::tempdir().unwrap();
    let files_b = tempfile::tempdir().unwrap();
    let store_a = file_store(&path).await;
    let session_a = bootstrap(&store_a, files_a.path()).await;
    std::fs::copy(
        crate::master_key::master_key_path(files_a.path()),
        crate::master_key::master_key_path(files_b.path()),
    )
    .unwrap();
    let store_b = file_store(&path).await;
    let session_b = bootstrap(&store_b, files_b.path()).await;
    assert_eq!(session_a.library_id, session_b.library_id);
    assert_ne!(session_a.node.node_id, session_b.node.node_id);

    // Node A enrols the plugin: one default instance, seeded from defaults.
    let key = "platform:bookclerk/shared-fixture";
    let instance = ensure_plugin_instance(&store_a, &ConfigActor::Bootstrap, key)
        .await
        .unwrap();
    let seeded = import_instance_config_if_absent(
        &store_a,
        &ConfigActor::Bootstrap,
        &instance.id,
        &fixture_schema(),
        &PluginInstanceConfigV1::empty(),
        "seed-shared-fixture",
    )
    .await
    .unwrap();

    // Node B enrols the same plugin key and lands on the same instance.
    let from_b = ensure_plugin_instance(&store_b, &ConfigActor::Bootstrap, key)
        .await
        .unwrap();
    assert_eq!(from_b.id, instance.id);
    let doc_b = load_instance_config(&store_b, &instance.id).await.unwrap();
    assert_eq!(doc_b.revision, seeded.revision);

    // An operator on node B writes; node A observes the new revision.
    let mut body = PluginInstanceConfigV1::empty();
    body.settings
        .insert("mode".into(), SettingValue::String("zip".into()));
    let applied = replace_instance_config(
        &store_b,
        &operator(),
        &instance.id,
        &fixture_schema(),
        seeded.revision,
        &body,
        "node-b-writes",
    )
    .await
    .unwrap();
    let InstanceConfigReplace::Applied(doc) = applied else {
        panic!("expected apply, got {applied:?}");
    };
    let seen_by_a = load_instance_config(&store_a, &instance.id).await.unwrap();
    assert_eq!(seen_by_a.revision, doc.revision);
    assert_eq!(seen_by_a.body.settings_json()["mode"], "zip");

    // Node A's write against the revision it last saw is rejected.
    let stale = replace_instance_config(
        &store_a,
        &operator(),
        &instance.id,
        &fixture_schema(),
        seeded.revision,
        &mode_device(),
        "node-a-stale",
    )
    .await
    .unwrap();
    assert_eq!(
        stale,
        InstanceConfigReplace::Conflict {
            current_revision: doc.revision,
        }
    );

    // A spawn on either node resolves the same CONFIG at the same revision.
    let grant = InstanceBindingGrant {
        config: true,
        secrets: false,
    };
    let on_a = resolve_instance_bindings(&store_a, &instance.id, &grant, &fixture_schema())
        .await
        .unwrap();
    let on_b = resolve_instance_bindings(&store_b, &instance.id, &grant, &fixture_schema())
        .await
        .unwrap();
    assert_eq!(on_a.config, on_b.config);
    assert_eq!(on_a.config_revision, doc.revision);
    assert_eq!(on_a.config.json_value().unwrap()["retries"], 2);

    // Deployments are node-scoped: the same instance is present on A and
    // absent on B, and each node reads the other's row without owning it.
    ensure_plugin_deployment(
        &store_a,
        &ConfigActor::Bootstrap,
        &instance.id,
        &session_a.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    ensure_plugin_deployment(
        &store_b,
        &ConfigActor::Bootstrap,
        &instance.id,
        &session_b.node.node_id,
        DesiredState::Absent,
    )
    .await
    .unwrap();
    let present_on_a = list_present_deployments_for_node(&store_b, &session_a.node.node_id)
        .await
        .unwrap();
    assert_eq!(present_on_a.len(), 1);
    assert_eq!(present_on_a[0].plugin_instance_id, instance.id);
    assert!(
        list_present_deployments_for_node(&store_a, &session_b.node.node_id)
            .await
            .unwrap()
            .is_empty()
    );
    let b_row = load_deployment_for_node(&store_a, &instance.id, &session_b.node.node_id)
        .await
        .unwrap()
        .expect("node B's row is visible from node A");
    assert_eq!(b_row.desired, DesiredState::Absent);
}

#[tokio::test]
async fn schema_pin_follows_the_package_version_and_prunes_documents() {
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    const KEY: &str = "platform:bookclerk/fxver";
    fn pin<'a>(version: &'a str, node: &'a str) -> impl Fn(&'a SettingsSchema) -> SchemaPin<'a> {
        move |schema| SchemaPin {
            plugin_key: KEY,
            manifest_id: "fxver",
            package_version: version,
            schema,
            families: &[],
            account_permissions: &[],
            node_id: node,
        }
    }

    // A version is required.
    let v1 = fixture_schema();
    let err = pin_plugin_schema(&store, &pin("", "node-a")(&v1))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("`version` is required"), "{err}");
    let err = pin_plugin_schema(&store, &pin("v1", "node-a")(&v1))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a semantic version"), "{err}");

    // First pin, then an unchanged re-run.
    let first = pin_plugin_schema(&store, &pin("0.1.0", "node-a")(&v1))
        .await
        .unwrap();
    assert_eq!(first.change, SchemaPinChange::Pinned);
    assert_eq!(first.schema.package_version, "0.1.0");
    let again = pin_plugin_schema(&store, &pin("0.1.0", "node-a")(&v1))
        .await
        .unwrap();
    assert_eq!(again.change, SchemaPinChange::Unchanged);
    assert_eq!(again.schema.recorded_at, first.schema.recorded_at);

    // A document written under 0.1.0 uses `retries` and a `token` secret ref.
    let instance = create_plugin_instance(&store, &operator(), KEY, "")
        .await
        .unwrap();
    let mut body = PluginInstanceConfigV1::empty();
    body.settings
        .insert("mode".into(), SettingValue::String("zip".into()));
    body.settings
        .insert("retries".into(), SettingValue::Number(3.into()));
    body.secret_refs.push(InstanceSecretRefV1 {
        key: "token".into(),
        name: "device_token".into(),
    });
    let seeded = import_instance_config_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &v1,
        &body,
        "seed-fxver",
    )
    .await
    .unwrap();

    // 0.2.0 drops `retries` and makes `token` a plain string: the newer
    // package re-pins and the document is pruned to what still validates.
    let v2 = SettingsSchema::new(vec![
        v1.get("mode").cloned().unwrap(),
        SettingSpec {
            key: "token".into(),
            label: String::new(),
            kind: SettingKind::String,
            values: Vec::new(),
            default: None,
            required: false,
            description: None,
            columns: Vec::new(),
            network: None,
            default_port: None,
            generated: false,
        },
    ]);
    let upgraded = pin_plugin_schema(&store, &pin("0.2.0", "node-b")(&v2))
        .await
        .unwrap();
    assert_eq!(
        upgraded.change,
        SchemaPinChange::Upgraded {
            previous_version: "0.1.0".into()
        }
    );
    assert_eq!(upgraded.schema.recorded_by_node, "node-b");
    let pruned = reconcile_instance_configs_to_schema(&store, KEY, &v2)
        .await
        .unwrap();
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].instance_id, instance.id.as_str());
    assert_eq!(pruned[0].removed_keys, vec!["retries", "token"]);
    assert_eq!(pruned[0].revision, seeded.revision + 1);
    assert_eq!(
        upgraded.schema.schema_sha256,
        schema_fingerprint(&v2).unwrap()
    );
    let doc = load_instance_config(&store, &instance.id).await.unwrap();
    assert_eq!(doc.revision, seeded.revision + 1);
    assert_eq!(doc.body.settings.len(), 1);
    assert_eq!(
        doc.body.settings.get("mode"),
        Some(&SettingValue::String("zip".into()))
    );
    assert!(doc.body.secret_refs.is_empty());
    doc.body.validate(&v2).expect("pruned document fits 0.2.0");
    assert!(
        reconcile_instance_configs_to_schema(&store, KEY, &v2)
            .await
            .unwrap()
            .is_empty(),
        "a fitting document is not rewritten"
    );
    // A value whose type no longer fits is dropped too (`mode` became an
    // integer), and the rewrite happens on any later pass, not only the one
    // that moved the pin.
    let v2_int = SettingsSchema::new(vec![
        SettingSpec {
            key: "mode".into(),
            label: String::new(),
            kind: SettingKind::Integer,
            values: Vec::new(),
            default: Some(serde_json::json!(1)),
            required: false,
            description: None,
            columns: Vec::new(),
            network: None,
            default_port: None,
            generated: false,
        },
        v2.get("token").cloned().unwrap(),
    ]);
    let retyped = reconcile_instance_configs_to_schema(&store, KEY, &v2_int)
        .await
        .unwrap();
    assert_eq!(retyped.len(), 1);
    assert_eq!(retyped[0].removed_keys, vec!["mode"]);
    let doc = load_instance_config(&store, &instance.id).await.unwrap();
    assert!(doc.body.settings.is_empty());
    doc.body.validate(&v2_int).expect("retyped document fits");

    // The node still on 0.1.0 is stale: the row is untouched and the
    // reconciler-side check agrees.
    let stale = pin_plugin_schema(&store, &pin("0.1.0", "node-a")(&v1))
        .await
        .unwrap();
    assert_eq!(
        stale.change,
        SchemaPinChange::Stale {
            local_version: "0.1.0".into()
        }
    );
    assert_eq!(stale.schema.package_version, "0.2.0");
    assert_eq!(stale.schema.recorded_by_node, "node-b");
    assert_eq!(stale.schema.schema, v2);
    assert_eq!(
        stale_against_pin(&store, KEY, "0.1.0")
            .await
            .unwrap()
            .map(|row| row.package_version),
        Some("0.2.0".into())
    );
    assert!(stale_against_pin(&store, KEY, "0.2.0")
        .await
        .unwrap()
        .is_none());
    assert!(stale_against_pin(&store, KEY, "0.3.0")
        .await
        .unwrap()
        .is_none());
    assert!(
        stale_against_pin(&store, "platform:bookclerk/never", "0.1.0")
            .await
            .unwrap()
            .is_none()
    );

    // Same version, different schema: re-pinned in place. The same schema
    // from a differently formatted manifest is unchanged.
    let repinned = pin_plugin_schema(&store, &pin("0.2.0", "node-a")(&v2_int))
        .await
        .unwrap();
    assert_eq!(repinned.change, SchemaPinChange::Repinned);
    assert_eq!(
        repinned.schema.schema_sha256,
        schema_fingerprint(&v2_int).unwrap()
    );
    assert_eq!(repinned.schema.recorded_by_node, "node-a");
    let same = pin_plugin_schema(&store, &pin("0.2.0", "node-b")(&v2_int))
        .await
        .unwrap();
    assert_eq!(same.change, SchemaPinChange::Unchanged);
    assert_eq!(same.schema.recorded_by_node, "node-a");
}

#[tokio::test]
async fn concurrent_pins_never_leave_an_older_version_on_top() {
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    const KEY: &str = "platform:bookclerk/fxrace";
    let schema_for = |key: &str| {
        SettingsSchema::new(vec![SettingSpec {
            key: key.into(),
            label: String::new(),
            kind: SettingKind::String,
            values: Vec::new(),
            default: None,
            required: false,
            description: None,
            columns: Vec::new(),
            network: None,
            default_port: None,
            generated: false,
        }])
    };
    let (v1, v2, v3) = (schema_for("one"), schema_for("two"), schema_for("three"));
    let first = pin_plugin_schema(
        &store,
        &SchemaPin {
            plugin_key: KEY,
            manifest_id: "fxrace",
            package_version: "0.1.0",
            schema: &v1,
            families: &[],
            account_permissions: &[],
            node_id: "node-0",
        },
    )
    .await
    .unwrap();
    assert_eq!(first.change, SchemaPinChange::Pinned);
    // Two nodes race from the same 0.1.0 read: whichever order the writes
    // land in, 0.3.0 ends on top and 0.2.0 reports itself stale or upgraded
    // from 0.1.0 (never over 0.3.0).
    let newer = SchemaPin {
        plugin_key: KEY,
        manifest_id: "fxrace",
        package_version: "0.3.0",
        schema: &v3,
        families: &[],
        account_permissions: &[],
        node_id: "node-a",
    };
    let older = SchemaPin {
        plugin_key: KEY,
        manifest_id: "fxrace",
        package_version: "0.2.0",
        schema: &v2,
        families: &[],
        account_permissions: &[],
        node_id: "node-b",
    };
    let (a, b) = tokio::join!(
        pin_plugin_schema(&store, &newer),
        pin_plugin_schema(&store, &older),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    // 0.3.0 upgrades from whatever landed before it: 0.1.0, or 0.2.0 when
    // the older pin won the race and itself upgraded from 0.1.0.
    match &a.change {
        SchemaPinChange::Upgraded { previous_version } if previous_version == "0.1.0" => {
            let older_outcome_ok = match &b.change {
                SchemaPinChange::Stale { .. } => true,
                SchemaPinChange::Upgraded { previous_version } => previous_version == "0.1.0",
                _ => false,
            };
            assert!(older_outcome_ok, "{:?}", b.change);
        }
        SchemaPinChange::Upgraded { previous_version } if previous_version == "0.2.0" => {
            assert_eq!(
                b.change,
                SchemaPinChange::Upgraded {
                    previous_version: "0.1.0".into()
                }
            );
        }
        other => panic!("0.3.0 must upgrade from 0.1.0 or 0.2.0: {other:?}"),
    }
    let pinned = load_plugin_schema(&store, KEY).await.unwrap().unwrap();
    assert_eq!(pinned.package_version, "0.3.0");
    assert_eq!(pinned.recorded_by_node, "node-a");
    assert_eq!(pinned.schema, v3);
    assert!(stale_against_pin(&store, KEY, "0.2.0")
        .await
        .unwrap()
        .is_some());
}

fn version_fixture(version: &str, payload: char) -> PluginVersion {
    PluginVersion {
        plugin_key: "cargo:https://index.crates.io/#bookclerk-plugin-demo".into(),
        version: version.into(),
        manifest_id: "demo".into(),
        manifest_toml: format!("id = \"demo\"\nversion = \"{version}\"\n"),
        settings: fixture_schema(),
        artifacts: vec![PluginArtifact {
            target: "any".into(),
            url: format!("{ARTIFACT_BLOB_SCHEME}{}", "a".repeat(64)),
            format: "tar.gz".into(),
            archive_root: ".".into(),
            archive_sha256: "a".repeat(64),
            payload_root_sha256: payload.to_string().repeat(64),
            executable: "guest".into(),
        }],
        publisher_verified: true,
        grant_json: String::new(),
        coordinate: String::new(),
        installed_at: String::new(),
        installed_by: String::new(),
    }
}

/// A plugin key keeps the manifest id its first version was installed
/// under: host variables, notification types and OIDC origins are named
/// after it, so a version that renames itself is refused.
#[tokio::test]
async fn a_version_cannot_change_the_plugins_alias() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    add_plugin_version(&store, &operator(), version_fixture("1.0.0", 'b'))
        .await
        .unwrap();
    let mut renamed = version_fixture("1.1.0", 'c');
    renamed.manifest_id = "s3_aws".into();
    let err = add_plugin_version(&store, &operator(), renamed.clone())
        .await
        .expect_err("another id under the same key");
    assert!(err.to_string().contains("s3_aws"), "{err}");
    assert!(load_version(&store, &renamed.plugin_key, "1.1.0")
        .await
        .unwrap()
        .is_none());
    add_plugin_version(&store, &operator(), version_fixture("1.1.0", 'c'))
        .await
        .unwrap();
}

#[tokio::test]
async fn installs_activate_roll_back_and_wake_every_node() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let session = bootstrap(&store, dir.path()).await;
    let node = session.node.node_id.clone();
    let key = version_fixture("1.0.0", 'b').plugin_key;

    let created = add_plugin_version(&store, &operator(), version_fixture("1.0.0", 'b'))
        .await
        .unwrap();
    assert!(matches!(created, AddVersion::Created(_)));
    assert_eq!(created.version().installed_by, "operator");
    let again = add_plugin_version(&store, &operator(), version_fixture("1.0.0", 'b'))
        .await
        .unwrap();
    assert!(
        matches!(again, AddVersion::Existing(_)),
        "same content is a no-op"
    );
    let err = add_plugin_version(&store, &operator(), version_fixture("1.0.0", 'c'))
        .await
        .expect_err("a version never changes content");
    assert!(err.to_string().contains("different content"), "{err}");
    let member = ConfigActor::Member { id: "u".into() };
    assert!(
        add_plugin_version(&store, &member, version_fixture("9.0.0", 'd'))
            .await
            .is_err()
    );

    assert!(load_active_version(&store, &key).await.unwrap().is_none());
    let (pointer, pin) = activate_version(&store, &operator(), &key, "1.0.0", &node)
        .await
        .unwrap();
    assert_eq!((pointer.version.as_str(), pointer.revision), ("1.0.0", 1));
    assert_eq!(pin.change, SchemaPinChange::Pinned);
    assert_eq!(
        load_active_version(&store, &key)
            .await
            .unwrap()
            .unwrap()
            .version,
        "1.0.0"
    );

    add_plugin_version(&store, &operator(), version_fixture("1.1.0", 'e'))
        .await
        .unwrap();
    let (pointer, pin) = activate_version(&store, &operator(), &key, "1.1.0", &node)
        .await
        .unwrap();
    assert_eq!(pointer.revision, 2);
    assert!(matches!(pin.change, SchemaPinChange::Upgraded { .. }));
    // Rollback: the pointer and the schema pin follow the older release.
    let (pointer, pin) = activate_version(&store, &operator(), &key, "1.0.0", &node)
        .await
        .unwrap();
    assert_eq!((pointer.version.as_str(), pointer.revision), ("1.0.0", 3));
    assert_eq!(
        pin.change,
        SchemaPinChange::RolledBack {
            previous_version: "1.1.0".into()
        }
    );
    // Re-activating the active version changes nothing.
    let (same, _) = activate_version(&store, &operator(), &key, "1.0.0", &node)
        .await
        .unwrap();
    assert_eq!(same.revision, 3);
    assert!(activate_version(&store, &operator(), &key, "7.0.0", &node)
        .await
        .is_err());

    let approved = approve_version_grant(&store, &operator(), &key, "1.0.0", "{\"ok\":true}")
        .await
        .unwrap();
    assert_eq!(approved.grant_json, "{\"ok\":true}");
    assert_eq!(list_versions(&store, Some(&key)).await.unwrap().len(), 2);

    assert!(clear_install(&store, &operator(), &key).await.unwrap());
    assert!(load_active_version(&store, &key).await.unwrap().is_none());
    assert!(!clear_install(&store, &operator(), &key).await.unwrap());

    let messages = node_messages(&store, &node).await;
    let version_moves: Vec<_> = messages
        .iter()
        .filter_map(|m| match m {
            NodeMessage::InstallChanged { version, .. } => Some(version.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        version_moves,
        ["1.0.0", "1.1.0", "1.0.0", "1.0.0", ""],
        "activate, update, rollback, grant approval, clear"
    );
}

#[tokio::test]
async fn artifact_blobs_are_capped_and_digest_checked() {
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let url = put_artifact_blob(&store, b"archive bytes").await.unwrap();
    let sha = url.strip_prefix(ARTIFACT_BLOB_SCHEME).expect("blob url");
    assert_eq!(
        load_artifact_blob(&store, sha).await.unwrap().as_deref(),
        Some(&b"archive bytes"[..])
    );
    assert_eq!(
        put_artifact_blob(&store, b"archive bytes").await.unwrap(),
        url
    );
    assert!(load_artifact_blob(&store, &"0".repeat(64))
        .await
        .unwrap()
        .is_none());
    let too_big = vec![0u8; MAX_ARTIFACT_BLOB_BYTES + 1];
    assert!(put_artifact_blob(&store, &too_big).await.is_err());
}

#[tokio::test]
async fn a_version_installed_through_one_connection_is_active_on_another() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let node_a = file_store(&path).await;
    let session = bootstrap(&node_a, dir.path()).await;
    let release = version_fixture("2.0.0", 'f');
    let key = release.plugin_key.clone();
    add_plugin_version(&node_a, &operator(), release)
        .await
        .unwrap();
    activate_version(&node_a, &operator(), &key, "2.0.0", &session.node.node_id)
        .await
        .unwrap();
    drop(node_a);
    let node_b = file_store(&path).await;
    let active = load_active_version(&node_b, &key)
        .await
        .unwrap()
        .expect("the pointer is a library record");
    assert_eq!(active.version, "2.0.0");
    assert_eq!(active.artifact_for("linux-x64-gnu").unwrap().target, "any");
    assert_eq!(
        load_plugin_schema(&node_b, &key)
            .await
            .unwrap()
            .unwrap()
            .package_version,
        "2.0.0"
    );
}

/// Asserts `result` is a not-found error naming `entity`.
///
/// The result itself is never printed: a row it carries could hold a
/// secret.
fn assert_missing<T>(result: Result<T>, entity: crate::EntityKind) {
    assert!(
        matches!(&result, Err(LibraryError::NotFound(missing)) if missing.entity == entity),
        "expected {entity} not found"
    );
}

/// Configuration lookups of rows that do not exist name the missing kind
/// (#559).
#[tokio::test]
async fn missing_configuration_rows_name_their_kind() {
    use crate::EntityKind;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let instance = PluginInstanceId::mint();
    assert_missing(
        ensure_plugin_deployment(
            &store,
            &operator(),
            &instance,
            "node-x",
            DesiredState::Present,
        )
        .await,
        EntityKind::PluginInstance,
    );
    assert_missing(
        replace_plugin_deployment(
            &store,
            &operator(),
            "no-such",
            1,
            DesiredState::Present,
            "op",
        )
        .await,
        EntityKind::PluginDeployment,
    );
    assert_missing(
        delete_plugin_deployment(&store, &operator(), "no-such").await,
        EntityKind::PluginDeployment,
    );
    assert_missing(
        activate_version(&store, &operator(), "path:x#y", "1.0.0", "node-x").await,
        EntityKind::PluginVersion,
    );
    assert_missing(
        approve_version_grant(&store, &operator(), "path:x#y", "1.0.0", "{}").await,
        EntityKind::PluginVersion,
    );
    assert_missing(
        require_plugin_schema(&store, "path:x#y").await,
        EntityKind::SettingsSchema,
    );
    assert_missing(
        load_instance_config(&store, &instance).await,
        EntityKind::Configuration,
    );
    assert_missing(
        load_node_runtime(&store, "node-x").await,
        EntityKind::Configuration,
    );
    assert_missing(
        set_node_owner(&store, &operator(), "node-x", None).await,
        EntityKind::Node,
    );
    assert_missing(
        set_node_labels(&store, &operator(), "node-x", &[]).await,
        EntityKind::Node,
    );
    assert_missing(
        resolve_instance_bindings(
            &store,
            &instance,
            &InstanceBindingGrant {
                config: false,
                secrets: false,
            },
            &bookclerk_plugin_abi::SettingsSchema::new(Vec::new()),
        )
        .await,
        EntityKind::PluginInstance,
    );
    assert_missing(
        put_plugin_placement(
            &store,
            &operator(),
            &instance,
            &PlacementSpec {
                replicas: Replicas::Count(1),
                constraints: Vec::new(),
            },
            None,
        )
        .await,
        EntityKind::PluginInstance,
    );
}

/// Every deployment and observation listing reads each row once in key
/// order, in keyset pages of one row as under the minimum database
/// profile's result limit.
#[tokio::test]
async fn deployment_listings_read_every_row_in_pages() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path())
        .await
        .with_db_capabilities(bookclerk_plugin_abi::DbCapabilities::host_minimum());
    let session = bootstrap(&store, dir.path()).await;
    let instance = create_plugin_instance(&store, &operator(), "platform:bookclerk/fixture", "")
        .await
        .unwrap();
    let mut nodes = vec![session.node.node_id.clone()];
    nodes.extend((0..3).map(|_| Uuid::new_v4().hyphenated().to_string()));
    let mut ids = Vec::new();
    for node in &nodes {
        let deployment = ensure_plugin_deployment(
            &store,
            &ConfigActor::Bootstrap,
            &instance.id,
            node,
            DesiredState::Present,
        )
        .await
        .unwrap();
        upsert_observation(
            &store,
            &DeploymentObservation {
                deployment_id: deployment.deployment_id.clone(),
                node_id: node.clone(),
                incarnation: "inc-1".into(),
                status: DeploymentStatus::Healthy,
                detail: String::new(),
                applied_config_revision: Some(1),
                observed_at: "2026-01-01T00:00:00Z".into(),
            },
        )
        .await
        .unwrap();
        ids.push(deployment.deployment_id);
    }
    let all: Vec<String> = list_all_deployments(&store)
        .await
        .unwrap()
        .into_iter()
        .map(|d| d.deployment_id)
        .collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert!(sorted.iter().all(|id| all.contains(id)));
    let mut ordered = all.clone();
    ordered.sort();
    assert_eq!(all, ordered, "by deployment id");

    let mut by_node: Vec<String> = list_deployments_for_instance(&store, &instance.id)
        .await
        .unwrap()
        .into_iter()
        .map(|d| d.node_id)
        .collect();
    let mut expected = nodes.clone();
    expected.sort();
    assert_eq!(by_node, expected, "by node id");
    by_node.dedup();
    assert_eq!(by_node.len(), nodes.len());

    for (node, id) in nodes.iter().zip(&ids) {
        let listed = list_deployments_for_node(&store, node).await.unwrap();
        assert!(listed.iter().any(|d| &d.deployment_id == id));
        let present = list_present_deployments_for_node(&store, node)
            .await
            .unwrap();
        assert!(present.iter().any(|d| &d.deployment_id == id));
        let observed = list_observations_for_deployment(&store, id).await.unwrap();
        assert_eq!(observed.len(), 1);
        assert_eq!(&observed[0].node_id, node);
    }
    let instances = list_all_plugin_instances(&store).await.unwrap();
    assert!(instances.iter().any(|i| i.id == instance.id));
}

/// [`fixture_schema`] with a `signing_key` the library makes.
fn schema_with_generated_key() -> bookclerk_plugin_abi::SettingsSchema {
    let mut schema = fixture_schema();
    let mut key = schema.get("token").expect("token").clone();
    key.key = "signing_key".into();
    key.generated = true;
    schema.settings.push(key);
    schema
}

#[tokio::test]
async fn a_key_the_library_makes_is_kept_until_it_is_cleared() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let schema = schema_with_generated_key();
    let mut ids = Vec::new();
    for n in 0..2 {
        let plugin = format!("platform:bookclerk/signer-{n}");
        let instance = create_plugin_instance(&store, &operator(), &plugin, "")
            .await
            .expect("instance");
        import_instance_config_if_absent(
            &store,
            &ConfigActor::Bootstrap,
            &instance.id,
            &schema,
            &mode_device(),
            &format!("import-signer-{n}"),
        )
        .await
        .expect("import");
        ids.push((instance.id, plugin));
    }
    let key_of = |id: PluginInstanceId| {
        let (store, schema) = (&store, &schema);
        async move {
            let grant = InstanceBindingGrant {
                config: true,
                secrets: true,
            };
            let resolved = resolve_instance_bindings(store, &id, &grant, schema)
                .await
                .expect("resolve");
            let secrets: serde_json::Value =
                serde_json::from_slice(&resolved.secrets.payload).expect("json");
            assert_eq!(secrets.as_object().expect("object").len(), 1);
            secrets["signing_key"].as_str().expect("a key").to_owned()
        }
    };
    let (first, plugin) = ids[0].clone();
    // Two computers that need the key first at once get the same one.
    let (left, right) = tokio::join!(key_of(first.clone()), key_of(first.clone()));
    assert_eq!(left, right);
    assert_eq!(key_of(first.clone()).await, left);
    assert_eq!(left.len(), 43);
    assert!(left
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));
    assert!(!bookclerk_config::redact_str(&format!("key={left}")).contains(&left));
    assert_ne!(key_of(ids[1].0.clone()).await, left);

    // It is stored sealed, and the document does not mention it.
    let rows = crate::entities::encrypted_secrets::Entity::find()
        .all(store.db())
        .await
        .expect("rows");
    assert!(rows.iter().all(|row| !format!("{row:?}").contains(&left)
        && !String::from_utf8_lossy(&row.ciphertext).contains(&left)));
    let document = load_instance_config(&store, &first)
        .await
        .expect("document");
    assert!(document.body.secret_refs.is_empty());

    clear_generated_secret(&store, &first, &plugin, &schema, "signing_key")
        .await
        .expect("clear");
    assert_ne!(key_of(first.clone()).await, left);
    for not_made in ["token", "mode", "missing"] {
        clear_generated_secret(&store, &first, &plugin, &schema, not_made)
            .await
            .expect_err("not the library's");
    }

    // An instance takes its secrets with it and leaves the other's.
    let other = key_of(ids[1].0.clone()).await;
    delete_plugin_instance(&store, &operator(), &first)
        .await
        .expect("delete");
    let rows = crate::entities::encrypted_secrets::Entity::find()
        .all(store.db())
        .await
        .expect("rows");
    assert!(rows
        .iter()
        .all(|row| row.account_id.as_deref() != Some(first.as_str())));
    assert_eq!(key_of(ids[1].0.clone()).await, other);
}

#[tokio::test]
async fn nobody_sets_a_key_the_library_makes() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let store = file_store(dir.path().join("library.db").as_path()).await;
    let _session = bootstrap(&store, dir.path()).await;
    let plugin = "platform:bookclerk/signer";
    let instance = create_plugin_instance(&store, &operator(), plugin, "")
        .await
        .expect("instance");
    // While the key was an ordinary secret, somebody set it.
    let mut before = schema_with_generated_key();
    before.settings.last_mut().expect("key").generated = false;
    let mut body = mode_device();
    set_secret_ref(&mut body, "signing_key");
    import_instance_config_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &instance.id,
        &before,
        &body,
        "import-signer",
    )
    .await
    .expect("import");
    seal_instance_secret(&store, &instance.id, plugin, "signing_key", "typed by hand")
        .await
        .expect("seal");

    let schema = schema_with_generated_key();
    assert!(body.validate(&schema).is_err());
    let pruned = reconcile_instance_configs_to_schema(&store, plugin, &schema)
        .await
        .expect("reconcile");
    assert_eq!(pruned[0].removed_keys, ["signing_key"]);
    let refused = InstanceBindingGrant {
        config: true,
        secrets: false,
    };
    resolve_instance_bindings(&store, &instance.id, &refused, &schema)
        .await
        .expect_err("secrets are not granted");
    let grant = InstanceBindingGrant {
        config: true,
        secrets: true,
    };
    let resolved = resolve_instance_bindings(&store, &instance.id, &grant, &schema)
        .await
        .expect("resolve");
    let text = String::from_utf8(resolved.secrets.payload).expect("text");
    assert!(text.contains("signing_key") && !text.contains("typed by hand"));
}
