//! A backend migration of a library whose control-plane state was written
//! through this crate: documents, identity, scopes, instances and archives
//! survive the copy. (Moved from `bookclerk_library::backend_migrate`'s
//! tests, which cannot reach this crate.)

use bookclerk_config::{Config, NamingProfile, OutputConfig};
use bookclerk_library::test_support::migrate_isolated_fixture;
use bookclerk_library::BackendMigrateOptions;
use tempfile::tempdir;

use crate::master_key::master_key_test_lock_async;
use crate::models::UserRole;
use crate::LibraryStore;
use crate::{
    assigned_patron_scope, audit_count, bootstrap_control_plane, change_count,
    default_instance_for_key, ensure_plugin_instance, load_artifact_blob,
    load_default_patron_scope, put_artifact_blob, replace_events, replace_output,
    set_default_patron_scope, verify_patron_administrator, ConfigActor, EventsReplace,
    OutputReplace, PatronScope, RuleEffect, ScopeField, ScopeRule, EVENTS_NAMESPACE,
    OUTPUT_NAMESPACE,
};

/// An empty, migrated in-memory library.
async fn memory_store() -> LibraryStore {
    LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    )
}

/// Copy options that write.
fn apply() -> BackendMigrateOptions {
    BackendMigrateOptions {
        dry_run: false,
        force: false,
    }
}

/// Configuration documents keep their bodies and revisions, the library
/// keeps its identity, and a restrictive default patron scope still
/// applies to a patron with no scope of their own, so reopening the
/// destination re-seeds nothing from TOML.
#[tokio::test]
async fn configuration_and_cluster_state_survive_the_copy() {
    let _guard = master_key_test_lock_async().await;
    let files = tempdir().unwrap();
    let scratch = files.path().join("cache");
    let source = memory_store().await;
    let dest = memory_store().await;
    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };

    let seed = Config {
        output: OutputConfig {
            create_cue: true,
            ..OutputConfig::default()
        },
        ..Config::default()
    };
    let session = bootstrap_control_plane(&source, files.path(), &scratch, None, &seed)
        .await
        .unwrap();

    let mut output_body = session.output.body.clone();
    output_body.naming_profile = NamingProfile::Audiobookshelf;
    let OutputReplace::Applied(output) = replace_output(
        &source,
        &operator,
        session.output.revision,
        &output_body,
        "migrate-test-output",
    )
    .await
    .unwrap() else {
        panic!("output replace did not apply");
    };
    let mut events_body = session.events.body.clone();
    events_body.retention_days = 3;
    let EventsReplace::Applied(events) = replace_events(
        &source,
        &operator,
        session.events.revision,
        &events_body,
        "migrate-test-events",
    )
    .await
    .unwrap() else {
        panic!("events replace did not apply");
    };
    assert_eq!(output.revision, 2);
    assert_eq!(events.revision, 2);

    let admin = source
        .create_user(UserRole::Administrator, Some("Ada"), None)
        .await
        .unwrap();
    let sam = source
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let actor = verify_patron_administrator(&source, admin.id)
        .await
        .unwrap();
    let kids = PatronScope {
        rules: vec![ScopeRule {
            field: ScopeField::Genre,
            value: "Kids".into(),
            effect: RuleEffect::Include,
        }],
        ..Default::default()
    };
    let default_scope = set_default_patron_scope(&source, &actor, kids.clone())
        .await
        .unwrap();
    assert!(default_scope.revision > 1, "imported, then replaced");

    let key = "platform:bookclerk/migrate-fixture";
    let instance = ensure_plugin_instance(&source, &ConfigActor::Bootstrap, key)
        .await
        .unwrap();
    // Larger than one chunk on every adapter, so the archive spans rows.
    let archive: Vec<u8> = (0..300 * 1024u32)
        .map(|n| u8::try_from(n % 251).unwrap())
        .collect();
    let url = put_artifact_blob(&source, &archive).await.unwrap();
    let sha = url.strip_prefix("blob:sha256:").unwrap().to_string();

    // A host already opened the destination (a reload onto the new
    // backend does): its identity, node row and seeded documents are
    // replaced, not a reason to refuse.
    bootstrap_control_plane(&dest, files.path(), &scratch, None, &Config::default())
        .await
        .unwrap();
    let summary = migrate_isolated_fixture(&source, &dest, &apply())
        .await
        .unwrap();
    assert_eq!(summary.tables["plugin_artifacts"], 1);
    assert_eq!(summary.tables["plugin_instance_defaults"], 1);
    assert_eq!(summary.tables["library_identity"], 1);

    // A different seed: stored documents win over it.
    let reopened = bootstrap_control_plane(&dest, files.path(), &scratch, None, &Config::default())
        .await
        .unwrap();
    assert_eq!(reopened.library_id, session.library_id);
    assert_eq!(reopened.node.node_id, session.node.node_id);
    assert_eq!(reopened.output, *output);
    assert_eq!(reopened.events, events);
    for namespace in [OUTPUT_NAMESPACE, EVENTS_NAMESPACE] {
        assert_eq!(
            audit_count(&dest, namespace).await.unwrap(),
            audit_count(&source, namespace).await.unwrap(),
            "{namespace} audit rows"
        );
        assert_eq!(
            change_count(&dest, namespace).await.unwrap(),
            change_count(&source, namespace).await.unwrap(),
            "{namespace} change rows"
        );
    }

    assert_eq!(
        load_default_patron_scope(&dest).await.unwrap(),
        Some(default_scope)
    );
    let assigned = assigned_patron_scope(&dest, sam.id).await.unwrap();
    assert!(!assigned.own, "Sam still follows the default");
    assert_eq!(assigned.scope, kids);

    let routed = default_instance_for_key(&dest, key).await.unwrap().unwrap();
    assert_eq!(routed.id, instance.id);
    assert_eq!(
        load_artifact_blob(&dest, &sha).await.unwrap(),
        Some(archive)
    );
}
