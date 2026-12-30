//! Host↔guest describe conformance against staged optional/example artifacts (+ platform in FILES_DIR).
//!
//! Requires:
//! - `BOOKCLERK_PLUGIN_ARTIFACTS` — optional + examples (`cargo stage-plugins --optional --examples`,
//!   or `--plugin <id>` for a subset run with `BOOKCLERK_STAGED_PLUGINS`)
//! - platform guests under `$BOOKCLERK_FILES_DIR/plugins/` (`cargo install-platform`)
//!
//! See the crate docs for `BOOKCLERK_STAGED_PLUGINS` / `BOOKCLERK_REQUIRE_STAGED_PLUGINS`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bookclerk_config::{Config, Paths};
use bookclerk_db_testkit::{BindingDatabase, Profile};
use bookclerk_plugin_e2e::{skip_or_fail, StagedScope, EXAMPLE_PLUGINS};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, discover_themes, packaged_theme, CliInvokeParams,
    Entrypoint, PluginFamily, PluginGrantStore, PluginSession, SearchCatalogParams,
    HOST_SHARED_ACCOUNT, OPERATOR_ACCOUNT,
};
use bookclerk_plugin_sdk::{
    CatalogField, CatalogSort, QueueBatch, QueueMessage, QueueResult, QueueRetry,
};

/// Per-plugin spawn/describe budget. A hung Cap'n Proto handshake must fail
/// the test rather than stall the e2e job until the runner timeout.
const STAGED_SPAWN_TIMEOUT: Duration = Duration::from_secs(45);
const STAGED_RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// The tiny model of the model plugin's own tests, for the jailed run.
#[path = "../../bookclerk-plugins/platform/ai-embedder/tests/support/tiny_model.rs"]
mod tiny_model;

/// Puts the tiny model, with every language pack, where the staged
/// `embedder` guest looks for models: `models/` in its data directory.
// Test helper: a failure here is the test failing.
#[allow(clippy::expect_used)]
fn install_tiny_model(config: &Config, plugin: &bookclerk_plugin_host::DiscoveredPlugin) {
    let models = bookclerk_plugin_host::plugin_data_dir(config, plugin)
        .expect("embedder data directory")
        .join("models");
    let _ = std::fs::remove_dir_all(&models);
    let model = tiny_model::write_model(&models, "tiny", bookclerk_model_pack::Pooling::Mean, "");
    model.add_even();
    model.add_odd();
}

/// The staged `embedder` guest, inside its jail, lists the tiny model and
/// gives the vectors the model's arithmetic gives: the jail lets it read
/// its model files and run a graph.
// Test helper: a failure here is the test failing.
#[allow(clippy::expect_used)]
async fn check_embedder(session: &PluginSession) {
    use bookclerk_plugin_sdk::ai::{check_models, check_run_output, embedding_vectors};
    use bookclerk_plugin_sdk::{AiEmbedText, AiInput, AiRunParams, AiTextEmbeddingsInput};

    let list = tokio::time::timeout(
        STAGED_RPC_TIMEOUT,
        session.ai(|stub| async move { stub.models().await }),
    )
    .await
    .expect("embedder models timed out")
    .expect("embedder models");
    check_models(&list).expect("embedder listing");
    let model = list
        .models
        .iter()
        .find(|model| model.model_id == "tiny")
        .unwrap_or_else(|| panic!("embedder must list the tiny model: {list:?}"))
        .clone();
    assert_eq!(model.languages, ["even", "odd"]);

    let texts = [
        "A detective in Victorian London",
        "探偵が指輪を守っている。",
    ];
    let input = AiInput {
        text_embeddings: AiTextEmbeddingsInput {
            texts: texts
                .iter()
                .map(|text| AiEmbedText {
                    text: (*text).to_owned(),
                    ..AiEmbedText::default()
                })
                .collect(),
        },
        ..AiInput::default()
    };
    let params = AiRunParams {
        model: model.model_id.clone(),
        input: input.clone(),
    };
    let reply = tokio::time::timeout(
        STAGED_RPC_TIMEOUT,
        session.ai(|stub| async move { stub.run(params).await }),
    )
    .await
    .expect("embedder run timed out")
    .expect("embedder run");
    check_run_output(&model, &input, &reply).expect("embedder reply");
    let output = &reply.output.text_embeddings;
    assert!(output.fallbacks.is_empty(), "{:?}", output.fallbacks);
    for (vector, text) in embedding_vectors(output).iter().zip(texts) {
        tiny_model::assert_close(vector, &tiny_model::expected(&tiny_model::framed(text)));
    }
    eprintln!("staged_plugins: embedder ran the tiny model in its jail");
}

/// The tiny speech model of the transcriber plugin's own tests, for the
/// jailed run.
#[path = "../../bookclerk-plugins/optional/ai-transcriber/tests/support/tiny_model.rs"]
mod tiny_speech_model;

/// Puts the tiny speech model where the staged `transcriber` guest looks
/// for models: `models/` in its data directory.
// Test helper: a failure here is the test failing.
#[allow(clippy::expect_used)]
fn install_tiny_speech_model(config: &Config, plugin: &bookclerk_plugin_host::DiscoveredPlugin) {
    let models = bookclerk_plugin_host::plugin_data_dir(config, plugin)
        .expect("transcriber data directory")
        .join("models");
    let _ = std::fs::remove_dir_all(&models);
    tiny_speech_model::write_model(&models, "tiny", true);
}

/// The staged `transcriber` guest, inside its jail, lists the tiny speech
/// model and transcribes test audio with it: the jail lets it read its
/// model files and run both graphs. The plugin's own tests hold the text
/// to the model's arithmetic; here the reply passes the host's checks and
/// is the same on a second run.
// Test helper: a failure here is the test failing.
#[allow(clippy::expect_used)]
async fn check_transcriber(session: &PluginSession) {
    use bookclerk_plugin_sdk::ai::{check_models, check_run_output, pack_speech_samples};
    use bookclerk_plugin_sdk::{AiInput, AiRunParams, AiSpeechToTextInput, AiTask};

    let list = tokio::time::timeout(
        STAGED_RPC_TIMEOUT,
        session.ai(|stub| async move { stub.models().await }),
    )
    .await
    .expect("transcriber models timed out")
    .expect("transcriber models");
    check_models(&list).expect("transcriber listing");
    let model = list
        .models
        .iter()
        .find(|model| model.model_id == "tiny")
        .unwrap_or_else(|| panic!("transcriber must list the tiny model: {list:?}"))
        .clone();
    assert_eq!(model.task, AiTask::SpeechToText);
    assert!(model.word_times);

    let input = AiInput {
        speech_to_text: AiSpeechToTextInput {
            audio: pack_speech_samples(&tiny_speech_model::audio(3, 0)),
            language: Some("en".to_owned()),
            hints: Vec::new(),
        },
        ..AiInput::default()
    };
    let mut texts = Vec::new();
    for _ in 0..2 {
        let params = AiRunParams {
            model: model.model_id.clone(),
            input: input.clone(),
        };
        let reply = tokio::time::timeout(
            STAGED_RPC_TIMEOUT,
            session.ai(|stub| async move { stub.run(params).await }),
        )
        .await
        .expect("transcriber run timed out")
        .expect("transcriber run");
        check_run_output(&model, &input, &reply).expect("transcriber reply");
        let output = reply.output.speech_to_text;
        assert_eq!(output.revision, model.revision);
        assert!(output.text.starts_with("he he"), "{:?}", output.text);
        let spoken: Vec<&str> = output.words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(spoken.join(" "), output.text);
        texts.push(output.text);
    }
    assert_eq!(texts[0], texts[1]);
    eprintln!("staged_plugins: transcriber ran the tiny model in its jail");
}

fn artifacts_dir() -> Option<PathBuf> {
    std::env::var_os("BOOKCLERK_PLUGIN_ARTIFACTS").map(PathBuf::from)
}

#[tokio::test]
async fn staged_first_party_plugins_describe() {
    let scope = StagedScope::from_env().unwrap_or_else(|e| panic!("{e}"));
    let Some(artifacts) = artifacts_dir() else {
        skip_or_fail(
            "BOOKCLERK_PLUGIN_ARTIFACTS is unset (run `cargo stage-plugins --optional --examples`)",
        );
        return;
    };
    assert!(
        artifacts.is_dir(),
        "BOOKCLERK_PLUGIN_ARTIFACTS is not a directory: {}",
        artifacts.display()
    );

    let files = match std::env::var_os("BOOKCLERK_FILES_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => {
            skip_or_fail("BOOKCLERK_FILES_DIR is unset (run `cargo install-platform`)");
            return;
        }
    };
    let ledger = bookclerk_sandbox::require_under_root(&files.join("install-ledger.json"), &files);
    assert!(
        ledger.as_ref().is_ok_and(|p| p.is_file()),
        "platform install ledger missing under {} (run cargo install-platform)",
        files.display()
    );

    // Optional/examples from artifacts; platform from FILES_DIR/plugins.
    std::env::set_var("BOOKCLERK_PLUGIN_DIRS", artifacts.as_os_str());
    let config = Config {
        paths: Some(Paths::from_files_dir(files)),
        ..Default::default()
    };

    let discovered_at = Instant::now();
    eprintln!("staged_plugins: discovering under FILES_DIR + PLUGIN_DIRS");
    let plugins = discover_plugins(&config).expect("discover");
    eprintln!(
        "staged_plugins: discovered {} plugins in {:?}",
        plugins.len(),
        discovered_at.elapsed()
    );
    // External spawn requires covering grants (platform sqlite/local auto-grant;
    // optional/examples need an explicit approve snapshot for this smoke test).
    let mut grants = PluginGrantStore::load(&config.paths().files_dir).expect("load grants");
    for plugin in &plugins {
        grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    }
    grants.save(&config.paths().files_dir).expect("save grants");

    let ids: Vec<_> = plugins.iter().map(|p| p.manifest.id.as_str()).collect();
    eprintln!("staged_plugins: scope {scope:?}");
    for expected in scope.required_ids() {
        assert!(
            ids.contains(&expected.as_str()),
            "expected plugin `{expected}` in {ids:?}"
        );
    }

    // A theme starts nothing: it is staged with every file it names, and is
    // not among the plugins.
    let themes = discover_themes(&config);
    for expected in scope.required_themes() {
        let theme = themes
            .iter()
            .find(|theme| theme.manifest.id == expected)
            .unwrap_or_else(|| panic!("expected theme `{expected}`"));
        packaged_theme(&theme.root, &theme.manifest)
            .unwrap_or_else(|e| panic!("theme {expected}: {e}"));
        assert!(
            !ids.contains(&expected),
            "theme `{expected}` is listed to run"
        );
    }

    for plugin in plugins.iter().filter(|p| scope.includes(&p.manifest.id)) {
        assert_eq!(
            plugin.manifest.api_version, 3,
            "plugin `{}` must be api_version 3",
            plugin.manifest.id
        );
        let families = plugin.manifest.families();
        let account = if families.contains(&PluginFamily::Source)
            || families.contains(&PluginFamily::Integration)
        {
            HOST_SHARED_ACCOUNT
        } else {
            OPERATOR_ACCOUNT
        };
        if let Some(reason) = plugin.manifest.unimplemented_surface() {
            eprintln!(
                "staged_plugins: {} declares an unimplemented surface ({reason})",
                plugin.manifest.id
            );
            let spawned = tokio::time::timeout(
                STAGED_SPAWN_TIMEOUT,
                PluginSession::spawn_for_account(plugin, &config, serde_json::json!({}), account),
            )
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "spawn {} timed out after {STAGED_SPAWN_TIMEOUT:?}",
                    plugin.manifest.id
                )
            });
            let err = spawned.err().expect("kv/queues must fail spawn");
            let message = err.to_string();
            assert!(
                message.contains("not implemented yet"),
                "{} spawn error must say not implemented yet ({reason}): {message}",
                plugin.manifest.id
            );
            continue;
        }
        if plugin.manifest.id == "embedder" {
            install_tiny_model(&config, plugin);
        }
        if plugin.manifest.id == "transcriber" {
            install_tiny_speech_model(&config, plugin);
        }
        eprintln!(
            "staged_plugins: spawn {} ({})",
            plugin.manifest.id,
            plugin.plugin_key().canonical()
        );
        let spawned_at = Instant::now();
        let session = tokio::time::timeout(
            STAGED_SPAWN_TIMEOUT,
            PluginSession::spawn_for_account(plugin, &config, serde_json::json!({}), account),
        )
        .await
        .unwrap_or_else(|_| {
            panic!(
                "spawn {} timed out after {STAGED_SPAWN_TIMEOUT:?}",
                plugin.manifest.id
            )
        })
        .unwrap_or_else(|e| panic!("spawn {}: {e}", plugin.manifest.id));
        eprintln!(
            "staged_plugins: spawned {} in {:?}",
            plugin.manifest.id,
            spawned_at.elapsed()
        );
        assert_eq!(session.id(), plugin.plugin_key().canonical());
        assert_eq!(session.alias(), plugin.manifest.id);
        let desc = tokio::time::timeout(STAGED_RPC_TIMEOUT, session.describe())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "describe {} timed out after {STAGED_RPC_TIMEOUT:?}",
                    plugin.manifest.id
                )
            })
            .unwrap_or_else(|e| panic!("describe {}: {e}", plugin.manifest.id));
        assert_eq!(desc.api_version, 3);
        assert_eq!(desc.id, plugin.manifest.id);
        assert_eq!(
            desc.capabilities,
            plugin.manifest.capabilities(),
            "{} describe() capabilities must equal plugin.toml",
            plugin.manifest.id
        );

        {
            let health = if session.has_entrypoint(Entrypoint::Storefront) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.storefront(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else if session.has_entrypoint(Entrypoint::RemoteLibrary) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.remote_library(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else if session.has_entrypoint(Entrypoint::Metadata) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.metadata(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else if session.has_entrypoint(Entrypoint::MediaDownload) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.media_download(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else if session.has_entrypoint(Entrypoint::MetadataFiles) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.metadata_files(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else if session.has_entrypoint(Entrypoint::Notifier) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.notifier(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else if session.has_entrypoint(Entrypoint::Ai) {
                tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    session.ai(|stub| async move { stub.health().await }),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else {
                None
            };
            if let Some(health) = health {
                // Neither has the server it reports on here.
                if !["audiobookshelf", "discord"].contains(&plugin.manifest.id.as_str()) {
                    assert!(
                        health.ok,
                        "{} health not ok: {health:?}",
                        plugin.manifest.id
                    );
                }
                let detail = Some(health.detail.as_str()).filter(|d| !d.is_empty());
                let expected_detail = match plugin.manifest.id.as_str() {
                    "echo_workerd_ts" => Some("echo workerd plugin ready"),
                    "echo_workerd_python" => Some("echo workerd python plugin ready"),
                    "echo_workerd_rust" => Some("echo workerd rust wasm plugin ready"),
                    "echo_workerd_fetch" => Some("echo workerd fetch plugin ready"),
                    "echo_native_node" => Some("echo_native_node ready"),
                    "echo_native_python" => Some("echo_native_python ready"),
                    _ => None,
                };
                if let Some(expected) = expected_detail {
                    assert_eq!(
                        detail,
                        Some(expected),
                        "{} must run under real workerd (run cargo ensure-workerd)",
                        plugin.manifest.id
                    );
                }
            }
        }

        if plugin.manifest.id == "embedder" {
            check_embedder(&session).await;
        }
        if plugin.manifest.id == "transcriber" {
            check_transcriber(&session).await;
        }

        // `[[databases]]` conformance: the registration the guest answers for
        // each binding applies on a plugin-owned unit under every capability
        // profile, so a migration the minimum advertisement refuses (a
        // statement past `maxPayloadBytes`, a refused DDL form) fails here
        // rather than at enrollment on an operator's adapter.
        for database in &plugin.manifest.databases {
            let migrations = tokio::time::timeout(
                STAGED_RPC_TIMEOUT,
                session.database_migrations(&database.binding),
            )
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{} database_migrations({}) timed out after {STAGED_RPC_TIMEOUT:?}",
                    plugin.manifest.id, database.binding
                )
            })
            .unwrap_or_else(|e| {
                panic!(
                    "{} database_migrations({}): {e}",
                    plugin.manifest.id, database.binding
                )
            });
            for profile in Profile::ALL {
                let unit = tokio::time::timeout(
                    STAGED_RPC_TIMEOUT,
                    BindingDatabase::open(profile, migrations.clone()),
                )
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "{} binding {} migrations under profile {} ran past {STAGED_RPC_TIMEOUT:?}",
                        plugin.manifest.id,
                        database.binding,
                        profile.name()
                    )
                })
                .unwrap_or_else(|e| {
                    panic!(
                        "{} binding {} migrations refused under profile {}: {e}",
                        plugin.manifest.id,
                        database.binding,
                        profile.name()
                    )
                });
                assert_eq!(unit.profile(), profile);
            }
            eprintln!(
                "staged_plugins: {} binding {} applies {} migration(s) under every profile",
                plugin.manifest.id,
                database.binding,
                migrations.len()
            );
        }

        // `[[queues.consumers]]` conformance: one `queue(batch)` call answers
        // exactly one result per message, in order. The Echo guests ack
        // everything except a `text` body of `retry`.
        if let Some(consumer) = plugin.manifest.queues.consumers.first() {
            let batch = QueueBatch {
                queue: consumer.queue.clone(),
                messages: vec![
                    QueueMessage {
                        id: "q-1".into(),
                        timestamp_unix_ms: 1_700_000_000_000,
                        body: br#"{"n":1}"#.to_vec(),
                        content_type: "json".into(),
                        attempts: 1,
                        source: "staged_plugins".into(),
                    },
                    QueueMessage {
                        id: "q-2".into(),
                        timestamp_unix_ms: 1_700_000_000_001,
                        body: b"retry".to_vec(),
                        content_type: "text".into(),
                        attempts: 2,
                        source: "staged_plugins".into(),
                    },
                ],
            };
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let results =
                tokio::time::timeout(STAGED_RPC_TIMEOUT, session.deliver_queue(batch, cancel))
                    .await
                    .unwrap_or_else(|_| {
                        panic!(
                            "{} queue(batch) timed out after {STAGED_RPC_TIMEOUT:?}",
                            plugin.manifest.id
                        )
                    })
                    .unwrap_or_else(|e| {
                        panic!("{} queue(batch) must answer: {e}", plugin.manifest.id)
                    });
            if EXAMPLE_PLUGINS.contains(&plugin.manifest.id.as_str()) {
                assert_eq!(
                    results,
                    vec![
                        QueueResult::Ack,
                        QueueResult::Retry(QueueRetry {
                            delay_seconds: 1,
                            reason: "echo retry".into(),
                        }),
                    ],
                    "{} queue(batch) must ack the json message and retry the `retry` text",
                    plugin.manifest.id
                );
            } else {
                // What it does with messages it doesn't know is its own.
                assert_eq!(
                    results.len(),
                    2,
                    "{} queue(batch) must answer every message",
                    plugin.manifest.id
                );
            }
            eprintln!(
                "staged_plugins: {} queue(batch) on `{}` ok",
                plugin.manifest.id, consumer.queue
            );
        }

        if plugin.manifest.id == "echo_workerd_fetch" && session.has_entrypoint(Entrypoint::Cli) {
            let params = CliInvokeParams {
                command: "fetch-example".into(),
                args: Default::default(),
            };
            let result = tokio::time::timeout(STAGED_RPC_TIMEOUT, session.cli_invoke(params))
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "echo_workerd_fetch fetch-example timed out after {STAGED_RPC_TIMEOUT:?}"
                    )
                })
                .unwrap_or_else(|e| panic!("echo_workerd_fetch fetch-example must answer: {e}"));
            let allowed = result
                .payload
                .json_value()
                .ok()
                .as_ref()
                .and_then(|v| v.get("allowed"))
                .and_then(|v| v.as_bool());
            match allowed {
                Some(true) => {
                    assert_eq!(
                        result.exit_code, 0,
                        "allowed Response must exit 0 regardless of HTTP status: {:?}",
                        result.stdout
                    );
                }
                Some(false) | None => {
                    eprintln!(
                        "echo_workerd_fetch fetch-example best-effort skip (no Response): exit={} stdout={:?} stderr={:?}",
                        result.exit_code, result.stdout, result.stderr
                    );
                }
            }
        }

        // A catalog-only storefront (no sign-in) publishes feeds and
        // refuses everything else, search included: it must name valid
        // feeds and refuse search as unsupported rather than fail. One whose
        // titles are free to take also needs no sign-in, but does search.
        let catalog_only = session.has_entrypoint(Entrypoint::Storefront)
            && desc.portal_auth_mode == bookclerk_plugin_abi::PortalAuthMode::None
            && !desc.catalog.open_titles
            && !desc.catalog.show_addresses;
        if catalog_only {
            let listed = match tokio::time::timeout(
                STAGED_RPC_TIMEOUT,
                session.storefront(|stub| async move { stub.list_feeds().await }),
            )
            .await
            {
                Err(_) => panic!(
                    "{} list_feeds timed out after {STAGED_RPC_TIMEOUT:?}",
                    plugin.manifest.id
                ),
                Ok(result) => result.unwrap_or_else(|e| {
                    panic!("{} list_feeds must succeed: {e}", plugin.manifest.id)
                }),
            };
            bookclerk_plugin_abi::validate_feed_list(&listed)
                .unwrap_or_else(|e| panic!("{} list_feeds is invalid: {e}", plugin.manifest.id));
            let params = SearchCatalogParams {
                query: "test".into(),
                region: "us".into(),
                limit: 1,
                page: 1,
                sort: CatalogSort::Relevance,
                field: CatalogField::Any,
                language: None,
            };
            let refused = tokio::time::timeout(
                STAGED_RPC_TIMEOUT,
                session.storefront(move |stub| async move { stub.search_catalog(params).await }),
            )
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{} search_catalog timed out after {STAGED_RPC_TIMEOUT:?}",
                    plugin.manifest.id
                )
            });
            let Err(err) = refused else {
                panic!("{} is catalog-only but answered search", plugin.manifest.id);
            };
            assert!(
                err.to_string().to_ascii_lowercase().contains("unsupported"),
                "{} refused search with {err}, not unsupported",
                plugin.manifest.id
            );
        } else if desc.catalog.show_addresses {
            // A store that finds shows by address needs one: it must refuse
            // a reading that names no show instead of failing or answering.
            let ask = bookclerk_plugin_abi::ListEpisodesParams {
                limit: 1,
                ..Default::default()
            };
            let refused = tokio::time::timeout(
                STAGED_RPC_TIMEOUT,
                session.storefront(move |stub| async move { stub.list_episodes(ask).await }),
            )
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{} list_episodes timed out after {STAGED_RPC_TIMEOUT:?}",
                    plugin.manifest.id
                )
            });
            assert!(
                refused.is_err(),
                "{} listed the episodes of a show with no address",
                plugin.manifest.id
            );
        } else if session.has_entrypoint(Entrypoint::Storefront) {
            let params = SearchCatalogParams {
                query: "test".into(),
                region: "us".into(),
                limit: 1,
                page: 1,
                sort: CatalogSort::Relevance,
                field: CatalogField::Any,
                language: None,
            };
            let hits = match tokio::time::timeout(
                STAGED_RPC_TIMEOUT,
                session.storefront(move |stub| async move { stub.search_catalog(params).await }),
            )
            .await
            {
                Err(_) => {
                    eprintln!(
                        "{} search_catalog skipped (timed out after {STAGED_RPC_TIMEOUT:?})",
                        plugin.manifest.id
                    );
                    continue;
                }
                Ok(Ok(hits)) => hits,
                Ok(Err(e)) if live_storefront_unavailable(&e) => {
                    eprintln!(
                        "{} search_catalog skipped (live storefront unavailable): {e}",
                        plugin.manifest.id
                    );
                    continue;
                }
                Ok(Err(e)) => panic!(
                    "{} search_catalog must succeed (empty ok): {e}",
                    plugin.manifest.id
                ),
            };
            assert!(
                hits.len() <= 1,
                "{} search_catalog returned more than limit: {}",
                plugin.manifest.id,
                hits.len()
            );
        }

        if plugin.manifest.id == "chirp" {
            // Chirp publishes its deals as feeds; `listFeeds` needs no
            // network, so the two feeds are always named.
            let listed = match tokio::time::timeout(
                STAGED_RPC_TIMEOUT,
                session.storefront(|stub| async move { stub.list_feeds().await }),
            )
            .await
            {
                Err(_) => {
                    eprintln!("chirp list_feeds skipped (timed out after {STAGED_RPC_TIMEOUT:?})");
                    continue;
                }
                Ok(Ok(listed)) => listed,
                Ok(Err(e)) => panic!("chirp list_feeds must succeed: {e}"),
            };
            bookclerk_plugin_abi::validate_feed_list(&listed)
                .unwrap_or_else(|e| panic!("chirp list_feeds is invalid: {e}"));
            let ids: Vec<&str> = listed.feeds.iter().map(|f| f.feed_id.as_str()).collect();
            assert_eq!(ids, ["top-deals", "free-deals"], "chirp feeds");
        }
    }

    // Two real plugins together: the host installs a model for `embedder`
    // and `echo_workerd_ts` runs it through its `AI` binding.
    let staged = |id: &str| {
        plugins
            .iter()
            .find(|plugin| plugin.manifest.id == id && scope.includes(id))
    };
    match (staged("embedder"), staged("echo_workerd_ts")) {
        (Some(embedder), Some(caller)) => {
            check_delivered_model_runs_for_another_plugin(&config, embedder, caller).await;
        }
        _ => eprintln!(
            "staged_plugins: cross-plugin model run skipped (needs embedder and echo_workerd_ts)"
        ),
    }

    std::env::remove_var("BOOKCLERK_PLUGIN_DIRS");
}

/// The host downloads a model for the staged `embedder` from a registry on
/// loopback, verifies it and puts it in the plugin's data directory; the
/// staged `echo_workerd_ts` guest then asks for the library's embedding
/// model through its `AI` binding and gets that model's vector, routed by
/// the host from one jail to the other.
// Test helper: a failure here is the test failing.
#[allow(clippy::expect_used)]
async fn check_delivered_model_runs_for_another_plugin(
    config: &Config,
    embedder: &bookclerk_plugin_host::DiscoveredPlugin,
    caller: &bookclerk_plugin_host::DiscoveredPlugin,
) {
    use bookclerk_integrations::{AiRouter, Integration, IntegrationRegistry};
    use bookclerk_plugin_catalog::model_fetch_testing::serve;
    use bookclerk_plugin_catalog::{DescriptionPin, ModelOffers};
    use bookclerk_plugin_host::{
        prepared_open_from_resolved, ExternalIntegration, ModelDelivery, ModelState, ModelWant,
        SessionServices,
    };
    use bookclerk_plugin_sdk::{AiTask, CliArg, ExtensibleConfig};

    // The model as its publisher would hold it, and a registry serving it
    // by digest.
    let published = tempfile::tempdir().expect("tempdir");
    let model = tiny_model::write_model(
        published.path(),
        "delivered",
        bookclerk_model_pack::Pooling::Mean,
        "",
    );
    model.add_even();
    model.add_odd();
    let mut blobs = std::collections::BTreeMap::new();
    let mut download_bytes = 0u64;
    let mut pin = None;
    for entry in std::fs::read_dir(&model.dir).expect("model directory") {
        let path = entry.expect("entry").path();
        let content = std::fs::read(&path).expect("model file");
        download_bytes += content.len() as u64;
        let described = DescriptionPin::of(&content);
        if path.file_name().is_some_and(|name| name == "model.json") {
            pin = Some(described.clone());
        }
        blobs.insert(described.sha256.as_str().to_owned(), content);
    }
    let pin = pin.expect("the model has a model.json");
    let offers = ModelOffers::parse(
        &serde_json::to_vec(&serde_json::json!({
            "registry": "registry.example/acme/models",
            "default": "delivered",
            "models": { "delivered": {
                "label": "Delivered",
                "summary": "The tiny model, downloaded by the host.",
                "model_json": { "bytes": pin.bytes, "sha256": pin.sha256.as_str() },
                "download_bytes": download_bytes,
                "memory_bytes": 1,
            } },
        }))
        .expect("json"),
    )
    .expect("offers");
    let (registry, _) = serve(blobs, None);

    // The embedder as a deployed model plugin, behind the node's router.
    let empty = || ExtensibleConfig::json(&serde_json::json!({}));
    let integration = tokio::time::timeout(
        STAGED_SPAWN_TIMEOUT,
        ExternalIntegration::spawn_prepared(
            embedder,
            config,
            SessionServices::default(),
            prepared_open_from_resolved(empty(), empty(), 0),
            false,
        ),
    )
    .await
    .expect("embedder spawn timed out")
    .expect("embedder spawn");
    let mut integrations = IntegrationRegistry::new();
    integrations.register(std::sync::Arc::new(integration) as std::sync::Arc<dyn Integration>);
    let router = std::sync::Arc::new(AiRouter::new(std::sync::Arc::new(
        tokio::sync::RwLock::new(integrations),
    )));
    // The model the loop above placed by hand is what the plugin lists now.
    let before = router
        .model_for(AiTask::TextEmbeddings)
        .await
        .expect("the embedder lists a model");
    assert_eq!(before.name(), "@embedder/tiny");

    // The host installs the offered model and drops the other.
    let data_dir = bookclerk_plugin_host::plugin_data_dir(config, embedder).expect("data dir");
    let delivery = ModelDelivery::new(std::sync::Arc::clone(&router), true, Some(registry));
    delivery.ensure(ModelWant {
        plugin_instance_id: "staged-embedder".into(),
        plugin_key: embedder.plugin_key().canonical().to_string(),
        plugin_id: embedder.manifest.id.clone(),
        serves: embedder.manifest.ai.serves.clone(),
        offers,
        chosen: None,
        data_dir: data_dir.clone(),
        memory_ceiling_bytes: 512 << 20,
    });
    let installed_by = Instant::now() + STAGED_RPC_TIMEOUT;
    loop {
        let status = delivery.status();
        let state = &status[0].models[0].state;
        if *state == ModelState::Installed {
            break;
        }
        assert!(
            Instant::now() < installed_by,
            "the model was not installed in time: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let models = data_dir.join(bookclerk_plugin_host::MODELS_DIR);
    assert!(models.join("delivered/model.json").is_file());
    assert!(!models.join("tiny").exists(), "the unused model stays");
    let chosen = router
        .model_for(AiTask::TextEmbeddings)
        .await
        .expect("the embedder lists the delivered model");
    assert_eq!(chosen.name(), "@embedder/delivered");

    // Another plugin runs it through `AI`.
    let services = SessionServices {
        ai: Some(std::sync::Arc::clone(&router)),
        ..SessionServices::default()
    };
    let session = tokio::time::timeout(
        STAGED_SPAWN_TIMEOUT,
        PluginSession::spawn_with(
            caller,
            config,
            serde_json::json!({}),
            HOST_SHARED_ACCOUNT,
            &[],
            services,
        ),
    )
    .await
    .expect("caller spawn timed out")
    .expect("caller spawn");
    let text = "A detective in Victorian London";
    let params = CliInvokeParams {
        command: "embed".into(),
        args: vec![CliArg {
            name: "text".into(),
            value: text.into(),
        }],
    };
    let result = tokio::time::timeout(STAGED_RPC_TIMEOUT, session.cli_invoke(params))
        .await
        .expect("embed timed out")
        .expect("embed must answer");
    assert_eq!(result.exit_code, 0, "embed failed: {:?}", result.stderr);
    let payload = result.payload.json_value().expect("embed payload");
    assert_eq!(payload["model"], "@embedder/delivered");
    let vector: Vec<f32> =
        serde_json::from_value(payload["vector"].clone()).expect("vector of numbers");
    tiny_model::assert_close(&vector, &tiny_model::expected(&tiny_model::framed(text)));
    eprintln!("staged_plugins: echo_workerd_ts ran the embedder's delivered model through AI");
}

/// True when a staged-plugin smoke call failed because a live storefront was down.
fn live_storefront_unavailable(err: &impl std::fmt::Display) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    http_error_status(&msg)
        || msg.contains("timed out")
        || msg.contains("timeout")
        || msg.contains("connection refused")
        || msg.contains("dns error")
        || msg.contains("error sending request")
}

/// True when `msg` (already lowercased) reports an HTTP 4xx/5xx from reqwest or SDK HTTP.
fn http_error_status(msg: &str) -> bool {
    if msg.contains("http status") {
        return true;
    }
    // SDK HTTP: `HTTP 500 Internal Server Error for {url}`
    let Some(after) = msg.split("http ").nth(1) else {
        return false;
    };
    after
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<u16>()
        .is_ok_and(|code| (400..600).contains(&code))
}

#[test]
fn live_storefront_unavailable_matches_sdk_http_status() {
    assert!(live_storefront_unavailable(
        &"internal: enrichment error: HTTP 500 Internal Server Error for https://api.audible.com/1.0/catalog/search"
    ));
    assert!(live_storefront_unavailable(&"http status 503"));
    assert!(live_storefront_unavailable(&"GraphQL HTTP 403: forbidden"));
    assert!(!live_storefront_unavailable(
        &"audible search_catalog must succeed (empty ok)"
    ));
}
