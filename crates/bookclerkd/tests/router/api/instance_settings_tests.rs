use bookclerk_plugin_abi::SettingSpec;

use crate::config_authority::PluginInstanceView;

/// An instance with one table setting whose default rows omit a
/// defaulted column.
// A fixed, valid literal.
#[allow(clippy::expect_used)]
fn view() -> PluginInstanceView {
    let table: SettingSpec = serde_json::from_value(serde_json::json!({
        "key": "mappings",
        "type": "table",
        "default": [{ "library": "main" }],
        "columns": [
            { "key": "library", "type": "string", "required": true },
            { "key": "watch", "type": "bool", "default": true }
        ]
    }))
    .expect("spec");
    PluginInstanceView {
        plugin_instance_id: "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b".into(),
        plugin_key: "example".into(),
        alias: "example".into(),
        display_name: String::new(),
        is_default: true,
        created_at: "2026-11-18T00:00:00Z".into(),
        schema: vec![table],
        families: vec!["integration".into()],
        config: None,
        deployments: Vec::new(),
        placement: None,
        storage_sync: None,
    }
}

#[test]
// The test's own literal value.
#[allow(clippy::expect_used)]
fn an_unset_table_shows_its_default_rows_with_column_defaults() {
    let group = super::instance_settings_group(&view(), None, "node-1", &[]);
    let option = group
        .settings
        .iter()
        .find(|option| option.key == "mappings")
        .expect("the table");
    let rows: serde_json::Value = serde_json::from_str(&option.value).expect("rows");
    assert_eq!(
        rows,
        serde_json::json!([{ "library": "main", "watch": true }])
    );
}

#[test]
// The test's own literal value.
#[allow(clippy::expect_used)]
fn a_secret_the_library_makes_has_no_field() {
    let mut view = view();
    let secret = |key: &str, generated: bool| -> SettingSpec {
        serde_json::from_value(serde_json::json!({
            "key": key, "type": "secret", "generated": generated
        }))
        .expect("spec")
    };
    view.schema = vec![secret("api_key", false), secret("signing_key", true)];
    let group = super::instance_settings_group(&view, None, "node-1", &[]);
    let keys: Vec<&str> = group.settings.iter().map(|o| o.key.as_str()).collect();
    assert!(keys.contains(&"api_key"), "{keys:?}");
    assert!(!keys.contains(&"signing_key"), "{keys:?}");
}

#[test]
// The test's own literal values.
#[allow(clippy::expect_used)]
fn an_account_setting_offers_the_plugins_active_accounts() {
    let account = |plugin_key: &str, id: &str, label: Option<&str>, status: &str| {
        bookclerk_library::AccountRecord {
            id: 1,
            plugin_key: plugin_key.into(),
            account_id: id.into(),
            source: "example".into(),
            marketplace: String::new(),
            label: label.map(Into::into),
            scan_enabled: false,
            connection_status: status.into(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    };
    let accounts = [
        account("example", "reader-1", Some("Front desk"), "active"),
        account("example", "gone", None, "revoked"),
        account("other", "elsewhere", None, "active"),
    ];
    let choices = |saved: &str| {
        super::account_choices("example", &accounts, saved)
            .into_iter()
            .map(|choice| (choice.value, choice.label))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        choices(""),
        vec![
            (String::new(), "None".to_string()),
            ("reader-1".to_string(), "Front desk (reader-1)".to_string()),
        ]
    );
    assert_eq!(
        choices("gone").last(),
        Some(&("gone".to_string(), "gone (not available)".to_string()))
    );

    let spec: SettingSpec = serde_json::from_value(serde_json::json!({
        "key": "lookup_account",
        "type": "account",
    }))
    .expect("spec");
    let group = super::instance_settings_group(
        &PluginInstanceView {
            schema: vec![spec],
            ..view()
        },
        None,
        "node-1",
        &accounts,
    );
    let option = group
        .settings
        .iter()
        .find(|option| option.key == "lookup_account")
        .expect("the account setting");
    assert_eq!(option.value_type, "string");
    assert_eq!(option.choices.as_ref().map(Vec::len), Some(2));
}

#[test]
fn model_status_carries_cost_fit_and_state() {
    use bookclerk_plugin_host::{ModelState, ModelStatus, PluginModels};

    let offer = |label: &str, download: u64, memory: u64| {
        serde_json::json!({
            "label": label,
            "summary": "A model.",
            "model_json": { "bytes": 1296, "sha256": "ab".repeat(32) },
            "download_bytes": download,
            "memory_bytes": memory,
        })
    };
    let offers = bookclerk_plugin_catalog::ModelOffers::parse(
        &serde_json::to_vec(&serde_json::json!({
            "registry": "ghcr.io/bookclerk/models",
            "default": "bekko-a8m",
            "models": {
                "bekko-a8m": offer("Bekko", 140_609_206, 220 << 20),
                "bekko-large": offer("Bekko (large)", 217_276_472, 380 << 20),
            },
        }))
        .expect("json"),
    )
    .expect("a model list");
    let status = |id: &str, state: ModelState| ModelStatus {
        model_id: id.to_owned(),
        offer: offers.get(id).expect("offered").clone(),
        state,
    };
    let view = super::PluginModelsView::from(PluginModels {
        plugin_instance_id: "pi_1".into(),
        plugin_key: "embedder".into(),
        chosen: "bekko-a8m".into(),
        // Room for the default model, not for the larger one.
        memory_ceiling_bytes: 256 << 20,
        models: vec![
            status(
                "bekko-a8m",
                ModelState::Downloading {
                    received_bytes: 1024,
                    total_bytes: 140_609_206,
                },
            ),
            status("bekko-large", ModelState::NotInstalled),
        ],
    });
    let json = serde_json::to_value(&view).expect("json");
    assert_eq!(json["setting"], "model");
    assert_eq!(json["chosen"], "bekko-a8m");
    assert_eq!(json["memory_ceiling_bytes"], 256 << 20);
    let bekko = &json["models"][0];
    assert_eq!(bekko["id"], "bekko-a8m");
    assert_eq!(bekko["label"], "Bekko");
    assert_eq!(bekko["download_bytes"], 140_609_206);
    assert_eq!(bekko["fits"], true);
    assert_eq!(bekko["state"], "downloading");
    assert_eq!(bekko["received_bytes"], 1024);
    assert!(bekko.get("detail").is_none());
    let large = &json["models"][1];
    assert_eq!(large["fits"], false);
    assert_eq!(large["state"], "not_installed");
    assert!(large.get("received_bytes").is_none());

    let state_of = |state: ModelState| {
        let view = super::PluginModelsView::from(PluginModels {
            plugin_instance_id: "pi_1".into(),
            plugin_key: "embedder".into(),
            chosen: "bekko-a8m".into(),
            memory_ceiling_bytes: 512 << 20,
            models: vec![status("bekko-a8m", state)],
        });
        serde_json::to_value(&view).expect("json")["models"][0].clone()
    };
    assert_eq!(state_of(ModelState::Checking)["state"], "checking");
    assert_eq!(state_of(ModelState::Installed)["state"], "installed");
    assert_eq!(state_of(ModelState::DownloadsOff)["state"], "downloads_off");
    let waiting = state_of(ModelState::Waiting {
        detail: "the registry answered 503".into(),
    });
    assert_eq!(waiting["state"], "waiting");
    assert_eq!(waiting["detail"], "the registry answered 503");
}

#[test]
// The test's own literal manifest.
#[allow(clippy::expect_used)]
fn an_installed_plugin_shows_its_manifest_description() {
    let toml = r#"api_version = 3
id = "example"
description = "Reads the files other apps keep beside a book."
version = "0.1.0"
runtime = "native"
command = "./example"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#;
    let manifest = bookclerk_plugin_host::PluginManifest::parse(toml).expect("manifest");
    let root = tempfile::tempdir().expect("temp dir");
    std::fs::write(root.path().join("plugin.toml"), toml).expect("write manifest");
    std::fs::write(root.path().join("example"), "").expect("write guest");
    let plugin = bookclerk_plugin_host::DiscoveredPlugin::try_new(
        manifest,
        root.path().to_path_buf(),
        root.path().join("example"),
        None,
    )
    .expect("discovered plugin");
    let described = super::instance_settings_group(&view(), Some(&plugin), "node-1", &[]);
    let json = serde_json::to_value(&described).expect("json");
    assert_eq!(
        json["description"],
        "Reads the files other apps keep beside a book."
    );
    let elsewhere = super::instance_settings_group(&view(), None, "node-1", &[]);
    let json = serde_json::to_value(&elsewhere).expect("json");
    assert!(json.get("description").is_none());
}
