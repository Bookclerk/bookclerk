//! Reads works' plot summaries from the metadata providers and embeds them
//! into the works' narrative vectors: one batch of the `passage_lookup` job
//! (see `docs/adr/storefront-feeds.md`, *Plot summaries*).
//!
//! A provider such as the `wikipedia` plugin answers
//! `MetadataProvider.passages` with free-licensed text about a work. A
//! store's blurb sells a book; a plot summary says what happens in it, so
//! folding it into the work's vector ([`crate::NARRATIVE_WEIGHT`]) lets
//! Discover tell apart books whose blurbs read alike. The text is embedded
//! once and kept with its credit: the library stores the narrative vector,
//! the passage and its source (title, page, revision, licence), and asks
//! again after [`bookclerk_library::PASSAGE_REFRESH`], when a changed
//! revision is embedded anew.

use bookclerk_enrich::{MetadataProviders, ProvidedPassage};
use bookclerk_library::{
    LibraryStore, NewVector, PassageWork, StoredPassage, WorkPassageOutcome, VECTOR_KIND_NARRATIVE,
};
use bookclerk_node_proto::{LookupIdentifier, LookupScheme};
use bookclerk_plugin_abi::{
    Identifier, IdentifierScheme, MetadataPassagesParams, MAX_PASSAGE_IDS, MAX_PASSAGE_LANGUAGES,
};
use chrono::{DateTime, Utc};

use crate::embed::{embed_checked, embed_text, is_stand_in, stored_dims, vector_to_bytes};
use crate::error::DiscoverError;
use crate::{EmbedFields, Embedder};

/// Works one batch asks about. Providers answer one work per call, and the
/// `wikipedia` plugin paces its own requests, so a batch is a few minutes
/// at most.
pub const PASSAGE_BATCH_WORKS: u64 = 8;

/// What one passage batch did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassageBatch {
    /// Works asked about.
    pub asked: usize,
    /// Works whose summary was embedded.
    pub found: usize,
    /// Works no provider had a summary of, or with nothing to ask by.
    pub none: usize,
    /// Works no provider could answer for; asked again after a backoff.
    pub failed: usize,
    /// Set when a provider asked to be called less often: how long it
    /// asked for. The batch stopped at that work, the works not answered
    /// stay due, and the caller asks no further batch until then.
    pub paused: Option<std::time::Duration>,
}

/// The languages a work's summary is asked in, most preferred first: the
/// work's own languages, then the languages the embedder's model was
/// loaded for, then English, each once by its primary subtag.
///
/// # Arguments
///
/// * `work` - Lower-cased languages of the work's expressions.
/// * `packs` - The model's languages, as [`bookclerk_library::VectorSpace::packs`]
///   stores them (comma-separated BCP 47 tags).
///
/// # Returns
///
/// At most [`MAX_PASSAGE_LANGUAGES`] tags the ABI accepts.
#[must_use]
pub fn passage_languages(work: &[String], packs: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let candidates = work
        .iter()
        .map(String::as_str)
        .chain(packs.split(','))
        .chain(std::iter::once("en"));
    for tag in candidates {
        let primary = tag
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let accepted =
            (2..=8).contains(&primary.len()) && primary.bytes().all(|b| b.is_ascii_lowercase());
        if accepted && !out.contains(&primary) {
            out.push(primary);
        }
        if out.len() == MAX_PASSAGE_LANGUAGES {
            break;
        }
    }
    out
}

/// The ABI identifier of a library identifier.
pub(crate) fn identifier(id: &LookupIdentifier) -> Identifier {
    let scheme = match id.scheme {
        LookupScheme::Asin => IdentifierScheme::Asin,
        LookupScheme::Isbn => IdentifierScheme::Isbn,
        LookupScheme::OpenlibraryEdition => IdentifierScheme::OpenLibraryEdition,
        LookupScheme::OpenlibraryWork => IdentifierScheme::OpenLibraryWork,
    };
    Identifier {
        scheme,
        value: id.value.clone(),
        marketplace: (!id.marketplace.is_empty()).then(|| id.marketplace.clone()),
    }
}

/// The lower-cased primary subtag of a language tag (`de` of `de-AT`).
pub(crate) fn primary_subtag(tag: &str) -> String {
    tag.split('-')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The passage to embed: the first in the most preferred language that
/// any passage is in, else the first.
fn best<'a>(passages: &'a [ProvidedPassage], languages: &[String]) -> Option<&'a ProvidedPassage> {
    languages
        .iter()
        .find_map(|language| {
            passages
                .iter()
                .find(|p| primary_subtag(&p.passage.language) == *language)
        })
        .or_else(|| passages.first())
}

/// Looks up one batch of due works (at most [`PASSAGE_BATCH_WORKS`]).
///
/// # Arguments
///
/// * `library` - The library whose works are read and whose passage
///   records and narrative vectors are written.
/// * `providers` - The deployed metadata providers.
/// * `embedder` - This node's embedder; the stand-in embeds no summaries,
///   since its vectors are not a model's.
/// * `now` - The time due works are judged against and answers recorded at.
///
/// # Returns
///
/// `None` when no provider is deployed, none answers `passages`, the
/// embedder is the stand-in or no work is due (the works stay due, so
/// deploying a provider or a model reads them); otherwise what the batch
/// did.
///
/// # Errors
///
/// Returns the library error of reading or recording, or the embedder's
/// error (nothing of the batch is recorded then, so it is asked again).
/// A provider that fails only marks its works failed; one that asks to be
/// called less often (or is still paused) ends the batch, see
/// [`PassageBatch::paused`].
pub async fn look_up_due_passages(
    library: &LibraryStore,
    providers: &dyn MetadataProviders,
    embedder: &mut dyn Embedder,
    now: DateTime<Utc>,
) -> Result<Option<PassageBatch>, DiscoverError> {
    if providers.provider_keys().is_empty() || is_stand_in(embedder.space()) {
        return Ok(None);
    }
    let space = embedder.space().clone();
    let due = library
        .works_due_for_passages(&space, now, PASSAGE_BATCH_WORKS)
        .await?;
    if due.is_empty() {
        return Ok(None);
    }
    let mut batch = PassageBatch::default();
    let mut outcomes: Vec<(PassageWork, WorkPassageOutcome)> = Vec::with_capacity(due.len());
    let mut found: Vec<(String, String, String)> = Vec::new();
    for work in due {
        if work.identifiers.is_empty() {
            outcomes.push((work, WorkPassageOutcome::None));
            continue;
        }
        let languages = passage_languages(&work.languages, &space.packs);
        let params = MetadataPassagesParams {
            identifiers: work
                .identifiers
                .iter()
                .take(MAX_PASSAGE_IDS)
                .map(identifier)
                .collect(),
            languages: languages.clone(),
        };
        let answer = providers.passages(&params).await;
        if !answer.answered && answer.failures.is_empty() {
            // Nobody answers the method: leave every work due, so a
            // provider deployed later is asked.
            return Ok(None);
        }
        // A provider that asked to slow down is not asked about the next
        // work: the batch stops here and the rest stay due.
        let pause = answer.failures.iter().filter_map(|f| f.retry_after).max();
        let outcome = match best(&answer.passages, &languages) {
            Some(chosen) => {
                let text = embed_text(&EmbedFields {
                    title: &work.title,
                    description: Some(&chosen.passage.text),
                    ..EmbedFields::default()
                });
                let source = StoredPassage {
                    provider: chosen.provider.clone(),
                    language: chosen.passage.language.clone(),
                    revision: chosen.passage.revision.clone(),
                    source_url: chosen.passage.source_url.clone(),
                    licence: chosen.passage.licence.clone(),
                    title: chosen.passage.title.clone(),
                    text: chosen.passage.text.clone(),
                };
                found.push((work.work_id.clone(), narrative_stamp(&source), text));
                WorkPassageOutcome::Found(source)
            }
            None if pause.is_some() => {
                batch.paused = pause;
                break;
            }
            None if !answer.failures.is_empty() => WorkPassageOutcome::Failed,
            None => WorkPassageOutcome::None,
        };
        outcomes.push((work, outcome));
        if pause.is_some() {
            batch.paused = pause;
            break;
        }
    }
    if !found.is_empty() {
        let texts: Vec<String> = found.iter().map(|(_, _, text)| text.clone()).collect();
        let vectors = embed_checked(embedder, &texts).await?;
        let bytes: Vec<Vec<u8>> = vectors.iter().map(|v| vector_to_bytes(v)).collect();
        let rows: Vec<NewVector<'_>> = found
            .iter()
            .zip(&bytes)
            .map(|((id, stamp, _), vector)| NewVector {
                target_id: id,
                vector,
                text_hash: stamp,
            })
            .collect();
        library
            .put_vectors(VECTOR_KIND_NARRATIVE, &space, stored_dims(embedder)?, &rows)
            .await?;
    }
    for (_, outcome) in &outcomes {
        match outcome {
            WorkPassageOutcome::Found(_) => batch.found += 1,
            WorkPassageOutcome::None => batch.none += 1,
            WorkPassageOutcome::Failed => batch.failed += 1,
        }
    }
    batch.asked = outcomes.len();
    library.record_work_passages(&outcomes, &space, now).await?;
    Ok(Some(batch))
}

/// What is stored beside a narrative vector to say what it was made from:
/// the passage's provider, language and revision, so a changed revision
/// is how a changed summary is seen.
fn narrative_stamp(source: &StoredPassage) -> String {
    format!(
        "{} {}:{}",
        source.provider, source.language, source.revision
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_put_the_works_first_then_the_models_then_english() {
        assert_eq!(
            passage_languages(&["de".into(), "fr-ca".into()], "en,de-AT,ja"),
            vec!["de", "fr", "en", "ja"]
        );
        assert_eq!(passage_languages(&[], ""), vec!["en"]);
    }

    #[test]
    fn languages_drop_what_the_abi_refuses_and_stop_at_its_cap() {
        let many: Vec<String> = ["aa", "bb", "cc", "dd", "ee", "ff", "gg", "hh", "ii"]
            .iter()
            .map(ToString::to_string)
            .collect();
        let out = passage_languages(&many, "");
        assert_eq!(out.len(), MAX_PASSAGE_LANGUAGES);
        assert_eq!(out.first().map(String::as_str), Some("aa"));
        assert_eq!(
            passage_languages(&["1x".into(), "".into()], " , "),
            vec!["en"]
        );
    }

    fn passage(provider: &str, language: &str) -> ProvidedPassage {
        ProvidedPassage {
            provider: provider.into(),
            passage: bookclerk_plugin_abi::MetadataPassage {
                language: language.into(),
                ..bookclerk_plugin_abi::MetadataPassage::default()
            },
        }
    }

    #[test]
    fn the_best_passage_is_in_the_most_preferred_language() {
        let passages = vec![passage("a", "en"), passage("b", "de-AT")];
        let chosen = best(&passages, &["de".into(), "en".into()]).expect("one");
        assert_eq!(chosen.provider, "b");
        let chosen = best(&passages, &["ja".into()]).expect("one");
        assert_eq!(chosen.provider, "a");
        assert!(best(&[], &["en".into()]).is_none());
    }

    #[test]
    fn identifiers_keep_their_scheme_and_marketplace() {
        let asin = identifier(&LookupIdentifier {
            scheme: LookupScheme::Asin,
            value: "B0".into(),
            marketplace: "us".into(),
        });
        assert_eq!(asin.scheme, IdentifierScheme::Asin);
        assert_eq!(asin.marketplace.as_deref(), Some("us"));
        let work = identifier(&LookupIdentifier {
            scheme: LookupScheme::OpenlibraryWork,
            value: "OL1W".into(),
            marketplace: String::new(),
        });
        assert_eq!(work.scheme, IdentifierScheme::OpenLibraryWork);
        assert_eq!(work.marketplace, None);
    }

    use async_trait::async_trait;
    use bookclerk_enrich::{ChaptersAnswer, MetadataAnswer, PassagesAnswer, ProviderFailure};
    use bookclerk_library::{NewBook, VectorSpace, VECTOR_KIND_WORK};
    use bookclerk_plugin_abi::{
        MetadataChaptersParams, MetadataLookupParams, MetadataPassage, MetadataSearchParams,
        PassageKind,
    };
    use std::sync::Mutex;

    use crate::{embed_dirty_works, HashEmbedder};

    /// Providers whose `passages` answers one fixed passage, a failure or
    /// nothing, and that remember what they were asked.
    struct Fixed {
        /// The revision the passage carries; `None` answers no passage.
        revision: Option<String>,
        /// Whether the method is answered at all.
        answered: bool,
        /// Whether a provider failed.
        fail: bool,
        /// The wait a failed provider asked for, when it asked to slow down.
        pause: Option<std::time::Duration>,
        /// The languages of every call, in call order.
        asked: Mutex<Vec<Vec<String>>>,
    }

    impl Fixed {
        fn new(revision: Option<&str>) -> Self {
            Self {
                revision: revision.map(str::to_string),
                answered: true,
                fail: false,
                pause: None,
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl MetadataProviders for Fixed {
        fn provider_keys(&self) -> Vec<String> {
            vec!["wikipedia".into()]
        }

        async fn lookup(&self, _params: &MetadataLookupParams) -> MetadataAnswer {
            MetadataAnswer::default()
        }

        async fn search(&self, _params: &MetadataSearchParams) -> MetadataAnswer {
            MetadataAnswer::default()
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }

        async fn passages(&self, params: &MetadataPassagesParams) -> PassagesAnswer {
            self.asked
                .lock()
                .expect("lock")
                .push(params.languages.clone());
            PassagesAnswer {
                passages: self
                    .revision
                    .iter()
                    .map(|revision| ProvidedPassage {
                        provider: "wikipedia".into(),
                        passage: MetadataPassage {
                            kind: PassageKind::Plot,
                            language: "en".into(),
                            text: "A boy inherits a desert planet. Spice and sandworms follow."
                                .into(),
                            source_url: format!(
                                "https://en.wikipedia.org/w/index.php?oldid={revision}"
                            ),
                            revision: revision.clone(),
                            licence: "CC-BY-SA-4.0".into(),
                            title: "Dune".into(),
                        },
                    })
                    .collect(),
                answered: self.answered,
                failures: if self.fail {
                    vec![ProviderFailure {
                        provider: "wikipedia".into(),
                        message: "rate limited".into(),
                        retry_after: self.pause,
                    }]
                } else {
                    Vec::new()
                },
            }
        }
    }

    /// A model's embedder: hash vectors under a model's space.
    struct Model {
        /// Makes the vectors.
        inner: HashEmbedder,
        /// The space it claims.
        space: VectorSpace,
    }

    impl Model {
        fn new() -> Self {
            Self {
                inner: HashEmbedder::new(16),
                space: VectorSpace {
                    model: "@embedder/m".into(),
                    revision: "r1".into(),
                    packs: "en,de".into(),
                },
            }
        }
    }

    #[async_trait]
    impl Embedder for Model {
        fn space(&self) -> &VectorSpace {
            &self.space
        }

        fn dimensions(&self) -> usize {
            self.inner.dimensions()
        }

        async fn embed(&mut self, texts: &[String]) -> crate::error::Result<Vec<Vec<f32>>> {
            self.inner.embed(texts).await
        }
    }

    /// A library of two works, one book each.
    async fn library() -> LibraryStore {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .expect("store");
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        for i in 0..2 {
            let book = NewBook::minimal(format!("B{i:09}"), "acct", "us", format!("Title {i}"));
            store.upsert_book(&book).await.expect("book");
        }
        store
    }

    fn at() -> DateTime<Utc> {
        Utc::now()
    }

    #[tokio::test]
    async fn summaries_are_embedded_folded_into_works_and_refreshed_by_revision() {
        let store = library().await;
        let mut model = Model::new();
        let space = model.space().clone();
        let providers = Fixed::new(Some("100"));
        let now = at();

        let batch = look_up_due_passages(&store, &providers, &mut model, now)
            .await
            .expect("lookup")
            .expect("a batch");
        assert_eq!(
            batch,
            PassageBatch {
                asked: 2,
                found: 2,
                none: 0,
                failed: 0,
                paused: None,
            }
        );
        assert_eq!(
            providers.asked.lock().expect("lock")[0],
            ["en", "de"],
            "the model's languages, English once"
        );
        let ids: Vec<String> = store
            .list_works()
            .await
            .expect("works")
            .into_iter()
            .map(|w| w.id)
            .collect();
        let narratives = store
            .stamped_vectors(VECTOR_KIND_NARRATIVE, &space, &ids)
            .await
            .expect("narratives");
        assert_eq!(narratives.len(), 2);
        assert!(narratives.values().all(|n| n.stamp == "wikipedia en:100"));
        // Nothing is due until the refresh.
        assert!(look_up_due_passages(&store, &providers, &mut model, now)
            .await
            .expect("again")
            .is_none());

        // The works' vectors fold the summaries in, and differ from the
        // vectors of their text alone.
        let pass = embed_dirty_works(&store, &mut model, None)
            .await
            .expect("embed");
        assert_eq!(pass.written, 2);
        let folded = store
            .stamped_vectors(VECTOR_KIND_WORK, &space, &ids)
            .await
            .expect("work vectors");
        assert!(folded.values().all(|v| v.stamp.contains("+n")));
        let again = embed_dirty_works(&store, &mut model, None)
            .await
            .expect("embed again");
        assert_eq!(again.written, 0);

        // A new revision at the refresh is embedded anew and the works
        // follow; a summary that is gone leaves the works' text alone.
        let later = now + bookclerk_library::PASSAGE_REFRESH;
        let revised = Fixed::new(Some("101"));
        look_up_due_passages(&store, &revised, &mut model, later)
            .await
            .expect("refresh")
            .expect("a batch");
        assert_eq!(
            embed_dirty_works(&store, &mut model, None)
                .await
                .expect("embed")
                .written,
            2
        );
        let gone = Fixed::new(None);
        let later = later + bookclerk_library::PASSAGE_REFRESH;
        let batch = look_up_due_passages(&store, &gone, &mut model, later)
            .await
            .expect("gone")
            .expect("a batch");
        assert_eq!(batch.none, 2);
        assert!(store
            .stamped_vectors(VECTOR_KIND_NARRATIVE, &space, &ids)
            .await
            .expect("narratives")
            .is_empty());
        embed_dirty_works(&store, &mut model, None)
            .await
            .expect("embed");
        let plain = store
            .stamped_vectors(VECTOR_KIND_WORK, &space, &ids)
            .await
            .expect("work vectors");
        assert!(plain.values().all(|v| !v.stamp.contains("+n")));
    }

    #[tokio::test]
    async fn nothing_is_asked_without_a_model_or_an_answering_provider() {
        let store = library().await;
        let providers = Fixed::new(Some("100"));
        let mut stand_in = HashEmbedder::default();
        assert!(
            look_up_due_passages(&store, &providers, &mut stand_in, at())
                .await
                .expect("stand-in")
                .is_none()
        );
        assert!(providers.asked.lock().expect("lock").is_empty());

        let mut model = Model::new();
        let mut silent = Fixed::new(None);
        silent.answered = false;
        assert!(look_up_due_passages(&store, &silent, &mut model, at())
            .await
            .expect("silent")
            .is_none());
        // The works stay due for a provider deployed later.
        assert_eq!(
            store
                .works_due_for_passages(model.space(), at(), 10)
                .await
                .expect("due")
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn a_failing_provider_marks_the_works_failed() {
        let store = library().await;
        let mut model = Model::new();
        let mut failing = Fixed::new(None);
        failing.fail = true;
        let batch = look_up_due_passages(&store, &failing, &mut model, at())
            .await
            .expect("lookup")
            .expect("a batch");
        assert_eq!(batch.failed, 2);
        assert!(store
            .works_due_for_passages(model.space(), at(), 10)
            .await
            .expect("due")
            .is_empty());
    }

    #[tokio::test]
    async fn a_provider_that_asks_to_slow_down_ends_the_batch() {
        let store = library().await;
        let mut model = Model::new();
        let mut paused = Fixed::new(None);
        paused.fail = true;
        paused.pause = Some(std::time::Duration::from_secs(90));
        let batch = look_up_due_passages(&store, &paused, &mut model, at())
            .await
            .expect("lookup")
            .expect("a batch");
        assert_eq!(batch.paused, Some(std::time::Duration::from_secs(90)));
        assert_eq!(batch.asked, 0, "the paused work is not recorded");
        assert_eq!(paused.asked.lock().expect("lock").len(), 1, "one call only");
        assert_eq!(
            store
                .works_due_for_passages(model.space(), at(), 10)
                .await
                .expect("due")
                .len(),
            2,
            "both works stay due"
        );

        // A summary another provider found is kept, and the batch still stops.
        let mut partly = Fixed::new(Some("7"));
        partly.fail = true;
        partly.pause = Some(std::time::Duration::from_secs(5));
        let batch = look_up_due_passages(&store, &partly, &mut model, at())
            .await
            .expect("lookup")
            .expect("a batch");
        assert_eq!((batch.asked, batch.found), (1, 1));
        assert_eq!(batch.paused, Some(std::time::Duration::from_secs(5)));
        assert_eq!(
            store
                .works_due_for_passages(model.space(), at(), 10)
                .await
                .expect("due")
                .len(),
            1
        );
    }
}
