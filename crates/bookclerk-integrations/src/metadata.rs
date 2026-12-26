//! The integration registry as the host's set of metadata providers.
//!
//! Every registered integration that exports the `metadata` entrypoint is a
//! provider. Calls go to each one in registration order; one that fails is
//! reported in the answer and does not stop the rest. Each call is bounded by
//! [`PROVIDER_CALL_TIMEOUT`], so a provider that hangs is reported as failed
//! and the next one is still asked.
//!
//! A provider that answers `rate_limited` is left alone for the wait it
//! named ([`DEFAULT_PROVIDER_PAUSE`] when it named none, at most
//! [`MAX_PROVIDER_PAUSE`]): until then every method reports it as failed,
//! with the time left, without calling it.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bookclerk_enrich::{
    ChaptersAnswer, EditionsAnswer, MetadataAnswer, MetadataProviders, PassagesAnswer,
    PersonAnswer, ProvidedChapters, ProvidedEditionGroup, ProvidedPassage, ProvidedPerson,
    ProvidedRecord, ProviderFailure,
};
use bookclerk_plugin_abi::{
    MetadataChaptersParams, MetadataEditionsParams, MetadataLookupParams, MetadataPassagesParams,
    MetadataPersonParams, MetadataSearchParams,
};
use tracing::warn;

use crate::error::{IntegrationError, Result};
use crate::registry::IntegrationRegistry;
use crate::traits::Integration;

/// Longest one metadata provider call may take before the host gives up on
/// it and asks the next provider. Covers the plugin's own outbound requests
/// (Open Library can take several seconds) with room to spare.
pub const PROVIDER_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a provider that asked to slow down without saying for how long
/// is left alone.
pub const DEFAULT_PROVIDER_PAUSE: Duration = Duration::from_secs(60);

/// Longest pause a provider's `Retry-After` can ask for; a longer one is
/// cut to this, so a wrong header cannot silence a provider for days.
pub const MAX_PROVIDER_PAUSE: Duration = Duration::from_secs(60 * 60);

/// When each paused provider, by PluginKey, may be called again. Process
/// wide, because the registry is rebuilt when plugins reload and the
/// service's limit is not.
fn pauses() -> &'static Mutex<HashMap<String, Instant>> {
    static PAUSES: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    PAUSES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long `provider` is still paused at `now`, if it is.
fn paused_for(provider: &str, now: Instant) -> Option<Duration> {
    let mut map = pauses().lock().ok()?;
    match map.get(provider) {
        Some(until) if *until > now => Some(until.duration_since(now)),
        Some(_) => {
            map.remove(provider);
            None
        }
        None => None,
    }
}

/// Pauses `provider` for `wait` from `now`, capped at [`MAX_PROVIDER_PAUSE`],
/// keeping a longer pause already set.
///
/// # Returns
///
/// The pause applied.
fn pause(provider: &str, wait: Option<Duration>, now: Instant) -> Duration {
    let wait = wait
        .unwrap_or(DEFAULT_PROVIDER_PAUSE)
        .min(MAX_PROVIDER_PAUSE);
    if let Ok(mut map) = pauses().lock() {
        let until = now + wait;
        let entry = map.entry(provider.to_string()).or_insert(until);
        if *entry < until {
            *entry = until;
        }
    }
    wait
}

/// Runs one provider call unless the provider is paused, and pauses it
/// when it answers `rate_limited`.
///
/// # Arguments
///
/// * `integration` - The provider asked.
/// * `call` - Its call; not started while the provider is paused.
///
/// # Errors
///
/// [`IntegrationError::RateLimited`] with the time left while the provider
/// is paused or when it asks to slow down (the applied pause), else the
/// call's own error or a timeout.
async fn ask<T>(integration: &dyn Integration, call: impl Future<Output = Result<T>>) -> Result<T> {
    let provider = integration.plugin_key();
    if let Some(left) = paused_for(provider, Instant::now()) {
        return Err(IntegrationError::RateLimited {
            message: "the provider asked to be called less often; still waiting".into(),
            retry_after: Some(left),
        });
    }
    match bounded(call).await {
        Err(IntegrationError::RateLimited {
            message,
            retry_after,
        }) => Err(IntegrationError::RateLimited {
            message,
            retry_after: Some(pause(provider, retry_after, Instant::now())),
        }),
        other => other,
    }
}

/// Runs one provider call, failing it once [`PROVIDER_CALL_TIMEOUT`] passes.
///
/// # Arguments
///
/// * `call` - The provider call.
///
/// # Errors
///
/// The call's own error, or a timeout error when it did not finish in time.
async fn bounded<T>(call: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(PROVIDER_CALL_TIMEOUT, call)
        .await
        .unwrap_or_else(|_| {
            Err(IntegrationError::message(format!(
                "no answer within {} s",
                PROVIDER_CALL_TIMEOUT.as_secs()
            )))
        })
}

/// Records a failed provider call in `failures` and logs it.
fn failed(
    failures: &mut Vec<ProviderFailure>,
    integration: &dyn Integration,
    err: &IntegrationError,
    method: &str,
) {
    warn!(
        plugin = integration.plugin_key(),
        method,
        error = %err,
        "metadata provider call failed"
    );
    failures.push(ProviderFailure {
        provider: integration.plugin_key().to_string(),
        message: err.to_string(),
        retry_after: match err {
            IntegrationError::RateLimited { retry_after, .. } => *retry_after,
            IntegrationError::Api { .. }
            | IntegrationError::Library(_)
            | IntegrationError::Config(_)
            | IntegrationError::Other(_)
            | IntegrationError::Message(_)
            | IntegrationError::Unavailable(_) => None,
        },
    });
}

#[async_trait]
impl MetadataProviders for IntegrationRegistry {
    fn provider_keys(&self) -> Vec<String> {
        self.metadata_providers()
            .iter()
            .map(|integration| integration.plugin_key().to_string())
            .collect()
    }

    async fn lookup(&self, params: &MetadataLookupParams) -> MetadataAnswer {
        let mut answer = MetadataAnswer::default();
        for integration in self.metadata_providers() {
            match ask(
                integration.as_ref(),
                integration.metadata_lookup(params.clone()),
            )
            .await
            {
                Ok(found) => {
                    answer
                        .records
                        .extend(found.into_iter().map(|record| ProvidedRecord {
                            provider: integration.plugin_key().to_string(),
                            record,
                        }))
                }
                Err(err) => failed(&mut answer.failures, integration.as_ref(), &err, "lookup"),
            }
        }
        answer
    }

    async fn lookup_within(
        &self,
        params: &MetadataLookupParams,
        limit: Duration,
    ) -> MetadataAnswer {
        let asked = self
            .metadata_providers()
            .into_iter()
            .map(|integration| async move {
                let call = ask(
                    integration.as_ref(),
                    integration.metadata_lookup(params.clone()),
                );
                let found = tokio::time::timeout(limit, call).await.unwrap_or_else(|_| {
                    Err(IntegrationError::message(format!(
                        "no answer within {} s",
                        limit.as_secs()
                    )))
                });
                (integration, found)
            });
        let mut answer = MetadataAnswer::default();
        for (integration, found) in futures::future::join_all(asked).await {
            match found {
                Ok(found) => {
                    answer
                        .records
                        .extend(found.into_iter().map(|record| ProvidedRecord {
                            provider: integration.plugin_key().to_string(),
                            record,
                        }))
                }
                Err(err) => failed(&mut answer.failures, integration.as_ref(), &err, "lookup"),
            }
        }
        answer
    }

    async fn search(&self, params: &MetadataSearchParams) -> MetadataAnswer {
        let mut answer = MetadataAnswer::default();
        for integration in self.metadata_providers() {
            match ask(
                integration.as_ref(),
                integration.metadata_search(params.clone()),
            )
            .await
            {
                Ok(found) => {
                    answer
                        .records
                        .extend(found.into_iter().map(|record| ProvidedRecord {
                            provider: integration.plugin_key().to_string(),
                            record,
                        }))
                }
                Err(err) => failed(&mut answer.failures, integration.as_ref(), &err, "search"),
            }
        }
        answer
    }

    async fn chapters(&self, params: &MetadataChaptersParams) -> ChaptersAnswer {
        let mut answer = ChaptersAnswer::default();
        for integration in self.metadata_providers() {
            match ask(
                integration.as_ref(),
                integration.metadata_chapters(params.clone()),
            )
            .await
            {
                Ok(layout) if layout.found => {
                    answer.found = Some(ProvidedChapters {
                        provider: integration.plugin_key().to_string(),
                        chapters: layout,
                    });
                    break;
                }
                Ok(_) => {}
                Err(err) => failed(&mut answer.failures, integration.as_ref(), &err, "chapters"),
            }
        }
        answer
    }

    async fn editions(&self, params: &MetadataEditionsParams) -> EditionsAnswer {
        let mut answer = EditionsAnswer::default();
        for integration in self.metadata_providers() {
            match ask(
                integration.as_ref(),
                integration.metadata_editions(params.clone()),
            )
            .await
            {
                Ok(Some(found)) => answer.groups.extend(found.groups.into_iter().map(|group| {
                    ProvidedEditionGroup {
                        provider: integration.plugin_key().to_string(),
                        group,
                    }
                })),
                Ok(None) => {}
                Err(err) => failed(&mut answer.failures, integration.as_ref(), &err, "editions"),
            }
        }
        answer
    }

    async fn passages(&self, params: &MetadataPassagesParams) -> PassagesAnswer {
        let mut answer = PassagesAnswer::default();
        for integration in self.metadata_providers() {
            match ask(
                integration.as_ref(),
                integration.metadata_passages(params.clone()),
            )
            .await
            {
                Ok(Some(found)) => {
                    answer.answered = true;
                    answer
                        .passages
                        .extend(found.passages.into_iter().map(|passage| ProvidedPassage {
                            provider: integration.plugin_key().to_string(),
                            passage,
                        }));
                }
                Ok(None) => {}
                Err(err) => {
                    answer.answered = true;
                    failed(&mut answer.failures, integration.as_ref(), &err, "passages");
                }
            }
        }
        answer
    }

    async fn person(&self, providers: &[String], params: &MetadataPersonParams) -> PersonAnswer {
        let mut answer = PersonAnswer::default();
        let asked = self
            .metadata_providers()
            .into_iter()
            .filter(|integration| providers.iter().any(|p| p == integration.plugin_key()));
        for integration in asked {
            match ask(
                integration.as_ref(),
                integration.metadata_person(params.clone()),
            )
            .await
            {
                Ok(Some(person)) => answer.people.push(ProvidedPerson {
                    provider: integration.plugin_key().to_string(),
                    person,
                }),
                Ok(None) => {}
                Err(err) => failed(&mut answer.failures, integration.as_ref(), &err, "person"),
            }
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use async_trait::async_trait;
    use bookclerk_enrich::MetadataProviders;
    use bookclerk_plugin_abi::{
        DomainEvent, EventResult, Identifier, MetadataChapter, MetadataChapters,
        MetadataChaptersParams, MetadataEditionGroup, MetadataEditions, MetadataEditionsParams,
        MetadataLookupParams, MetadataRecord, MetadataSearchParams,
    };

    use crate::error::{IntegrationError, Result};
    use crate::registry::IntegrationRegistry;
    use crate::traits::{Integration, IntegrationContext};
    use crate::types::IntegrationHealth;

    /// How a fake provider answers every call.
    #[derive(Clone, Copy)]
    enum Mode {
        /// Not a metadata provider at all.
        NotProvider,
        /// Answers with one record titled after the key, and a layout.
        Answers,
        /// Answers with nothing and no layout.
        Empty,
        /// Fails every call.
        Fails,
        /// Never answers.
        Hangs,
        /// Answers `rate_limited` with this `Retry-After`.
        Throttles(Option<std::time::Duration>),
    }

    struct Fake {
        key: &'static str,
        mode: Mode,
        /// Calls this fake received, of any method.
        calls: Arc<AtomicUsize>,
    }

    impl Fake {
        fn records(&self) -> Result<Vec<MetadataRecord>> {
            match self.mode {
                Mode::Answers => Ok(vec![MetadataRecord {
                    title: self.key.into(),
                    ..MetadataRecord::default()
                }]),
                Mode::Empty | Mode::NotProvider => Ok(Vec::new()),
                Mode::Fails => Err(IntegrationError::message("boom")),
                Mode::Throttles(retry_after) => Err(throttled(retry_after)),
                Mode::Hangs => unreachable!("hanging fakes never get here"),
            }
        }

        /// Counts the call, then waits forever when this fake hangs.
        async fn maybe_hang(&self) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if matches!(self.mode, Mode::Hangs) {
                std::future::pending::<()>().await;
            }
        }
    }

    #[async_trait]
    impl Integration for Fake {
        fn id(&self) -> &str {
            self.key
        }

        async fn start(&self, _ctx: IntegrationContext) -> Result<()> {
            Ok(())
        }

        async fn deliver_domain_event(&self, _event: DomainEvent) -> Result<EventResult> {
            Ok(EventResult::Ack)
        }

        async fn health(&self) -> Result<IntegrationHealth> {
            Ok(IntegrationHealth {
                id: self.key.into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }

        fn supports_metadata(&self) -> bool {
            !matches!(self.mode, Mode::NotProvider)
        }

        async fn metadata_lookup(
            &self,
            _params: MetadataLookupParams,
        ) -> Result<Vec<MetadataRecord>> {
            self.maybe_hang().await;
            self.records()
        }

        async fn metadata_search(
            &self,
            _params: MetadataSearchParams,
        ) -> Result<Vec<MetadataRecord>> {
            self.maybe_hang().await;
            self.records()
        }

        async fn metadata_editions(
            &self,
            params: MetadataEditionsParams,
        ) -> Result<Option<MetadataEditions>> {
            self.maybe_hang().await;
            match self.mode {
                Mode::Answers => Ok(Some(MetadataEditions {
                    groups: params
                        .identifiers
                        .into_iter()
                        .map(|identifier| MetadataEditionGroup {
                            identifier,
                            ..MetadataEditionGroup::default()
                        })
                        .collect(),
                })),
                Mode::Empty => Ok(None),
                Mode::NotProvider => Ok(Some(MetadataEditions::default())),
                Mode::Fails => Err(IntegrationError::message("boom")),
                Mode::Throttles(retry_after) => Err(throttled(retry_after)),
                Mode::Hangs => unreachable!("hanging fakes never get here"),
            }
        }

        async fn metadata_chapters(
            &self,
            _params: MetadataChaptersParams,
        ) -> Result<MetadataChapters> {
            self.maybe_hang().await;
            match self.mode {
                Mode::Answers => Ok(MetadataChapters {
                    found: true,
                    chapters: vec![MetadataChapter {
                        title: self.key.into(),
                        ..MetadataChapter::default()
                    }],
                    ..MetadataChapters::default()
                }),
                Mode::Empty | Mode::NotProvider => Ok(MetadataChapters::default()),
                Mode::Fails => Err(IntegrationError::message("boom")),
                Mode::Throttles(retry_after) => Err(throttled(retry_after)),
                Mode::Hangs => unreachable!("hanging fakes never get here"),
            }
        }
    }

    /// The error a provider answering `rate_limited` comes back as.
    fn throttled(retry_after: Option<std::time::Duration>) -> IntegrationError {
        IntegrationError::RateLimited {
            message: "slow down".into(),
            retry_after,
        }
    }

    fn registry(fakes: Vec<Fake>) -> IntegrationRegistry {
        let mut registry = IntegrationRegistry::new();
        for fake in fakes {
            registry.register(Arc::new(fake));
        }
        registry
    }

    #[tokio::test]
    async fn every_provider_answers_in_order_and_failures_are_reported() {
        let registry = registry(vec![
            Fake {
                key: "plain",
                mode: Mode::NotProvider,
                calls: Arc::default(),
            },
            Fake {
                key: "broken",
                mode: Mode::Fails,
                calls: Arc::default(),
            },
            Fake {
                key: "first",
                mode: Mode::Answers,
                calls: Arc::default(),
            },
            Fake {
                key: "empty",
                mode: Mode::Empty,
                calls: Arc::default(),
            },
            Fake {
                key: "second",
                mode: Mode::Answers,
                calls: Arc::default(),
            },
        ]);
        assert_eq!(registry.metadata_providers().len(), 4);
        assert_eq!(
            registry.provider_keys(),
            ["broken", "first", "empty", "second"],
            "only metadata providers, in the order they are asked"
        );
        assert!(IntegrationRegistry::new().provider_keys().is_empty());
        for answer in [
            registry.lookup(&MetadataLookupParams::default()).await,
            registry.search(&MetadataSearchParams::default()).await,
        ] {
            let providers: Vec<_> = answer.records.iter().map(|r| r.provider.as_str()).collect();
            assert_eq!(providers, ["first", "second"]);
            assert_eq!(answer.records[0].record.title, "first");
            assert_eq!(answer.failures.len(), 1);
            assert_eq!(answer.failures[0].provider, "broken");
            assert!(answer.failures[0].message.contains("boom"));
            assert!(answer.incomplete());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_provider_times_out_and_the_next_is_still_asked() {
        let registry = registry(vec![
            Fake {
                key: "stuck",
                mode: Mode::Hangs,
                calls: Arc::default(),
            },
            Fake {
                key: "first",
                mode: Mode::Answers,
                calls: Arc::default(),
            },
        ]);
        let started = tokio::time::Instant::now();
        let quick = registry
            .lookup_within(
                &MetadataLookupParams::default(),
                std::time::Duration::from_secs(6),
            )
            .await;
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(6));
        for answer in [
            quick,
            registry.lookup(&MetadataLookupParams::default()).await,
            registry.search(&MetadataSearchParams::default()).await,
        ] {
            assert_eq!(answer.records.len(), 1);
            assert_eq!(answer.records[0].provider, "first");
            assert_eq!(answer.failures.len(), 1);
            assert_eq!(answer.failures[0].provider, "stuck");
            assert!(answer.failures[0].message.contains("no answer"));
        }
        let chapters = registry.chapters(&MetadataChaptersParams::default()).await;
        assert_eq!(chapters.found.map(|c| c.provider).as_deref(), Some("first"));
        assert_eq!(chapters.failures[0].provider, "stuck");
    }

    #[tokio::test]
    async fn chapters_stop_at_the_first_layout() {
        let counters: [Arc<AtomicUsize>; 4] = Default::default();
        let fake = |key, mode, calls: &Arc<AtomicUsize>| Fake {
            key,
            mode,
            calls: calls.clone(),
        };
        let providers = registry(vec![
            fake("broken", Mode::Fails, &counters[0]),
            fake("empty", Mode::Empty, &counters[1]),
            fake("first", Mode::Answers, &counters[2]),
            fake("second", Mode::Answers, &counters[3]),
        ]);
        let answer = providers.chapters(&MetadataChaptersParams::default()).await;
        let found = answer.found.expect("a layout");
        assert_eq!(found.provider, "first");
        assert_eq!(found.chapters.chapters[0].title, "first");
        assert_eq!(answer.failures.len(), 1);
        let asked: Vec<usize> = counters.iter().map(|c| c.load(Ordering::SeqCst)).collect();
        assert_eq!(
            asked,
            [1, 1, 1, 0],
            "each provider up to the first layout is asked once, none after it"
        );

        let none = registry(vec![Fake {
            key: "empty",
            mode: Mode::Empty,
            calls: Arc::default(),
        }])
        .chapters(&MetadataChaptersParams::default())
        .await;
        assert!(none.found.is_none());
        assert!(none.failures.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn editions_gather_every_answering_provider() {
        let fake = |key, mode| Fake {
            key,
            mode,
            calls: Arc::default(),
        };
        let providers = registry(vec![
            fake("first", Mode::Answers),
            fake("silent", Mode::Empty),
            fake("broken", Mode::Fails),
            fake("stuck", Mode::Hangs),
            fake("second", Mode::Answers),
        ]);
        let params = MetadataEditionsParams {
            identifiers: vec![Identifier {
                value: "9780593135204".into(),
                ..Identifier::default()
            }],
            media_kinds: Vec::new(),
            credential: Default::default(),
        };
        let answer = providers.editions(&params).await;
        let from: Vec<&str> = answer.groups.iter().map(|g| g.provider.as_str()).collect();
        assert_eq!(from, ["first", "second"]);
        let failed: Vec<&str> = answer
            .failures
            .iter()
            .map(|f| f.provider.as_str())
            .collect();
        assert_eq!(failed, ["broken", "stuck"], "unsupported is not a failure");
    }

    #[tokio::test]
    async fn default_methods_refuse() {
        struct Plain;
        #[async_trait]
        impl Integration for Plain {
            fn id(&self) -> &str {
                "plain"
            }
            async fn start(&self, _ctx: IntegrationContext) -> Result<()> {
                Ok(())
            }
            async fn deliver_domain_event(&self, _event: DomainEvent) -> Result<EventResult> {
                Ok(EventResult::Ack)
            }
            async fn health(&self) -> Result<IntegrationHealth> {
                Err(IntegrationError::message("unused"))
            }
        }
        let plain = Plain;
        assert!(!plain.supports_metadata());
        for err in [
            plain
                .metadata_lookup(MetadataLookupParams::default())
                .await
                .unwrap_err(),
            plain
                .metadata_search(MetadataSearchParams::default())
                .await
                .unwrap_err(),
            plain
                .metadata_chapters(MetadataChaptersParams::default())
                .await
                .unwrap_err(),
        ] {
            assert!(err.to_string().contains("does not provide metadata"));
        }
        assert_eq!(
            plain
                .metadata_editions(MetadataEditionsParams::default())
                .await
                .expect("the default answers nothing"),
            None
        );
        assert!(!plain.supports_media_download());
        let err = plain
            .download_media(bookclerk_plugin_abi::MediaDownloadParams {
                urls: vec!["https://a.example/1.jpg".into()],
                max_bytes: 1,
                conditions: Vec::new(),
                media: bookclerk_plugin_abi::RemoteMedia::Image,
                ..bookclerk_plugin_abi::MediaDownloadParams::default()
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("does not download media"), "{err}");
    }

    #[tokio::test]
    async fn a_provider_that_asks_to_slow_down_is_left_alone_until_its_wait_passes() {
        use std::time::{Duration, Instant};

        let throttled_calls = Arc::new(AtomicUsize::new(0));
        let peer_calls = Arc::new(AtomicUsize::new(0));
        let providers = registry(vec![
            Fake {
                key: "test-throttled-30s",
                mode: Mode::Throttles(Some(Duration::from_secs(30))),
                calls: throttled_calls.clone(),
            },
            Fake {
                key: "test-throttle-peer",
                mode: Mode::Answers,
                calls: peer_calls.clone(),
            },
        ]);
        let first = providers.lookup(&MetadataLookupParams::default()).await;
        assert_eq!(first.records.len(), 1, "the other provider still answers");
        assert_eq!(first.failures[0].retry_after, Some(Duration::from_secs(30)));
        let second = providers.search(&MetadataSearchParams::default()).await;
        assert_eq!(second.records.len(), 1);
        let left = second.failures[0].retry_after.expect("still paused");
        assert!(left > Duration::ZERO && left <= Duration::from_secs(30));
        assert_eq!(
            throttled_calls.load(Ordering::SeqCst),
            1,
            "a paused provider is not called"
        );
        assert_eq!(peer_calls.load(Ordering::SeqCst), 2);

        // No wait named: the default; a long one is cut to the cap.
        let quiet = registry(vec![Fake {
            key: "test-throttled-unnamed",
            mode: Mode::Throttles(None),
            calls: Arc::default(),
        }])
        .lookup(&MetadataLookupParams::default())
        .await;
        assert_eq!(
            quiet.failures[0].retry_after,
            Some(super::DEFAULT_PROVIDER_PAUSE)
        );
        let long = registry(vec![Fake {
            key: "test-throttled-days",
            mode: Mode::Throttles(Some(Duration::from_secs(3 * 86_400))),
            calls: Arc::default(),
        }])
        .lookup(&MetadataLookupParams::default())
        .await;
        assert_eq!(
            long.failures[0].retry_after,
            Some(super::MAX_PROVIDER_PAUSE)
        );

        // A pause that has passed is forgotten, and a shorter one never
        // shortens a longer one.
        let now = Instant::now();
        super::pause("test-pause-expiry", Some(Duration::from_secs(1)), now);
        assert!(super::paused_for("test-pause-expiry", now).is_some());
        assert_eq!(
            super::paused_for("test-pause-expiry", now + Duration::from_secs(2)),
            None
        );
        super::pause("test-pause-keep", Some(Duration::from_secs(100)), now);
        super::pause("test-pause-keep", Some(Duration::from_secs(1)), now);
        assert_eq!(
            super::paused_for("test-pause-keep", now),
            Some(Duration::from_secs(100))
        );
    }
}
