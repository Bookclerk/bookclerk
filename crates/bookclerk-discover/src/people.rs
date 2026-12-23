//! Reads the biographies and pictures of authors and narrators from the
//! metadata providers: one batch of the `person_lookup` job (see
//! `docs/internals/discovery.md`, *Biographies and pictures*).
//!
//! Every provider is asked about a person by their name, their store and
//! catalog ids and a few of their books, and what each answers is kept
//! apart, so a page can choose and credit its source. A provider that fails
//! keeps what it said before and is asked again after a backoff.

use bookclerk_enrich::{MetadataProviders, ProvidedPerson};
use bookclerk_library::{LibraryStore, PersonProfile, PersonRole, PersonToLookUp};
use bookclerk_plugin_abi::{
    validate_metadata_person_params, CreditRole, MetadataPersonParams, PersonBiography, PersonId,
    MAX_PERSON_IDS, MAX_PERSON_WORK_IDS,
};
use chrono::{DateTime, Utc};

use crate::error::DiscoverError;
use crate::passages::{identifier, passage_languages, primary_subtag};

/// People one batch asks about. Providers answer one person per call and
/// pace their own requests, so a batch is a few minutes at most.
pub const PERSON_BATCH: u64 = 8;

/// What one batch of person lookups did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PersonBatch {
    /// People asked about.
    pub asked: usize,
    /// People a provider knows a biography or picture of.
    pub found: usize,
    /// People every provider answered about and none knows.
    pub none: usize,
    /// People a provider failed on; asked about again after a backoff, with
    /// what the other providers said kept.
    pub failed: usize,
    /// Set when a provider asked to be called less often: how long it asked
    /// for. The batch stopped at that person and the rest stay due.
    pub paused: Option<std::time::Duration>,
}

/// The request for one person, in `languages`.
fn params(person: &PersonToLookUp, languages: Vec<String>) -> MetadataPersonParams {
    MetadataPersonParams {
        name: person.name.trim().to_string(),
        roles: person
            .roles
            .iter()
            .map(|role| match role {
                PersonRole::Author => CreditRole::Author,
                PersonRole::Narrator => CreditRole::Narrator,
            })
            .collect(),
        ids: person
            .ids
            .iter()
            .take(MAX_PERSON_IDS)
            .map(|id| PersonId {
                source: id.scheme.clone(),
                value: id.value.clone(),
                marketplace: (!id.marketplace.is_empty()).then(|| id.marketplace.clone()),
            })
            .collect(),
        work_identifiers: person
            .work_identifiers
            .iter()
            .take(MAX_PERSON_WORK_IDS)
            .map(identifier)
            .collect(),
        languages,
    }
}

/// The biography to keep of one provider's: the first in the most
/// preferred language any of them is in, else the first.
fn best(biographies: Vec<PersonBiography>, languages: &[String]) -> Option<PersonBiography> {
    let at = languages
        .iter()
        .find_map(|language| {
            biographies
                .iter()
                .position(|b| primary_subtag(&b.language) == *language)
        })
        .unwrap_or(0);
    biographies.into_iter().nth(at)
}

/// What is kept of one provider's answer: one biography and one picture.
fn profile(answer: ProvidedPerson, languages: &[String]) -> PersonProfile {
    PersonProfile {
        provider: answer.provider,
        biography: best(answer.person.biographies, languages),
        picture: answer.person.pictures.into_iter().next(),
    }
}

/// The answer of a provider that does not know a person.
fn unknown_to(provider: &str) -> PersonProfile {
    PersonProfile {
        provider: provider.to_string(),
        biography: None,
        picture: None,
    }
}

/// Looks up one batch of due people (at most [`PERSON_BATCH`]).
///
/// # Arguments
///
/// * `library` - The library whose people are read and whose profiles are
///   written.
/// * `providers` - The deployed metadata providers.
/// * `now` - The time due people are judged against and answers recorded
///   at.
///
/// # Returns
///
/// `None` when no provider is deployed or nobody is due; otherwise what the
/// batch did.
///
/// # Errors
///
/// Returns the library error of reading or recording. A provider that
/// fails only marks the person failed; one that asks to be called less
/// often ends the batch, see [`PersonBatch::paused`].
pub async fn look_up_due_people(
    library: &LibraryStore,
    providers: &dyn MetadataProviders,
    now: DateTime<Utc>,
) -> Result<Option<PersonBatch>, DiscoverError> {
    let keys = providers.provider_keys();
    let due = library
        .people_due_for_lookup(&keys, now, PERSON_BATCH)
        .await?;
    if due.is_empty() {
        return Ok(None);
    }
    let mut batch = PersonBatch::default();
    for person in due {
        let languages = passage_languages(&person.languages, "");
        let request = params(&person, languages.clone());
        batch.asked += 1;
        if validate_metadata_person_params(&request).is_err() {
            // A name no provider can be asked by.
            let nothing: Vec<PersonProfile> =
                person.due_with.iter().map(|p| unknown_to(p)).collect();
            library
                .record_person_lookup(&person.contributor_id, &nothing, &[], now)
                .await?;
            batch.none += 1;
            continue;
        }
        let answer = providers.person(&person.due_with, &request).await;
        let pause = answer.failures.iter().filter_map(|f| f.retry_after).max();
        let failed: Vec<String> = answer.failures.into_iter().map(|f| f.provider).collect();
        let mut profiles: Vec<PersonProfile> = answer
            .people
            .into_iter()
            .map(|p| profile(p, &languages))
            .collect();
        // A provider without the method knows nobody; with no answer of its
        // own it would stay due for everyone.
        for key in &person.due_with {
            if !failed.contains(key) && !profiles.iter().any(|p| p.provider == *key) {
                profiles.push(unknown_to(key));
            }
        }
        library
            .record_person_lookup(&person.contributor_id, &profiles, &failed, now)
            .await?;
        if !failed.is_empty() {
            batch.failed += 1;
        } else if profiles
            .iter()
            .any(|p| p.biography.is_some() || p.picture.is_some())
        {
            batch.found += 1;
        } else {
            batch.none += 1;
        }
        batch.paused = pause;
        if pause.is_some() {
            break;
        }
    }
    Ok(Some(batch))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use bookclerk_enrich::{
        ChaptersAnswer, MetadataAnswer, PassagesAnswer, PersonAnswer, ProviderFailure,
    };
    use bookclerk_library::entities::expressions;
    use bookclerk_library::NewBook;
    use bookclerk_plugin_abi::{
        MetadataChaptersParams, MetadataLookupParams, MetadataPassagesParams, MetadataPerson,
        MetadataSearchParams, PersonPicture,
    };

    use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _, Set};

    use super::*;

    /// Providers that give the answers they were made with, in order, and
    /// remember whom they were asked about.
    struct Scripted {
        /// The deployed providers' keys.
        keys: Vec<String>,
        /// The answers left; empty answers after the last.
        answers: Mutex<VecDeque<PersonAnswer>>,
        /// Every request, in call order.
        asked: Mutex<Vec<MetadataPersonParams>>,
        /// The providers each request went to, in call order.
        called: Mutex<Vec<Vec<String>>>,
    }

    impl Scripted {
        fn new(answers: impl IntoIterator<Item = PersonAnswer>) -> Self {
            Self {
                keys: vec!["wikipedia".into()],
                answers: Mutex::new(answers.into_iter().collect()),
                asked: Mutex::new(Vec::new()),
                called: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl MetadataProviders for Scripted {
        fn provider_keys(&self) -> Vec<String> {
            self.keys.clone()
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

        async fn passages(&self, _params: &MetadataPassagesParams) -> PassagesAnswer {
            PassagesAnswer::default()
        }

        async fn person(
            &self,
            providers: &[String],
            params: &MetadataPersonParams,
        ) -> PersonAnswer {
            self.called.lock().expect("lock").push(providers.to_vec());
            self.asked.lock().expect("lock").push(params.clone());
            self.answers
                .lock()
                .expect("lock")
                .pop_front()
                .unwrap_or_default()
        }
    }

    fn biography(language: &str, text: &str) -> PersonBiography {
        PersonBiography {
            language: language.into(),
            text: text.into(),
            source_name: "Wikipedia".into(),
            source_url: None,
            revision: None,
            licence: None,
        }
    }

    fn known(biographies: Vec<PersonBiography>) -> PersonAnswer {
        PersonAnswer {
            people: vec![ProvidedPerson {
                provider: "wikipedia".into(),
                person: MetadataPerson {
                    biographies,
                    pictures: vec![PersonPicture {
                        image_url: "https://img.example/a.jpg".into(),
                        source_name: "Wikimedia Commons".into(),
                        source_url: None,
                        credit: None,
                        licence: None,
                    }],
                },
            }],
            failures: Vec::new(),
        }
    }

    fn unknown() -> PersonAnswer {
        PersonAnswer {
            people: vec![ProvidedPerson {
                provider: "wikipedia".into(),
                person: MetadataPerson::default(),
            }],
            failures: Vec::new(),
        }
    }

    fn failing(retry_after: Option<std::time::Duration>) -> PersonAnswer {
        PersonAnswer {
            people: Vec::new(),
            failures: vec![ProviderFailure {
                provider: "wikipedia".into(),
                message: "busy".into(),
                retry_after,
            }],
        }
    }

    /// A library holding a German book by one author and one narrator.
    async fn library() -> LibraryStore {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .expect("library");
        library
            .upsert_account("audible", "acct", "de", None, true, "audible")
            .await
            .expect("account");
        let mut book = NewBook::minimal("B001", "acct", "de", "Momo");
        book.authors = Some("Michael Ende".into());
        book.narrators = Some("Gert Heidenreich".into());
        let saved = library.upsert_book(&book).await.expect("book");
        let work = library
            .work_of_holding(&saved.holding_id)
            .await
            .expect("read")
            .expect("work");
        expressions::Entity::update_many()
            .set(expressions::ActiveModel {
                language: Set(Some("de".into())),
                ..Default::default()
            })
            .filter(expressions::Column::WorkId.eq(work.clone()))
            .exec(library.db())
            .await
            .expect("language");
        library.refresh_library_works(&[work]).await.expect("index");
        library
    }

    #[tokio::test]
    async fn a_batch_keeps_the_readers_language_and_who_is_not_known() {
        let library = library().await;
        let providers = Scripted::new([
            known(vec![
                biography("en", "English."),
                biography("de", "Deutsch."),
            ]),
            unknown(),
        ]);
        let batch = look_up_due_people(&library, &providers, Utc::now())
            .await
            .expect("batch")
            .expect("people were due");
        assert_eq!((batch.asked, batch.found, batch.none), (2, 1, 1));
        let asked = providers.asked.lock().expect("lock").clone();
        assert_eq!(asked[0].languages, ["de", "en"]);
        let library_people: Vec<&str> = asked.iter().map(|p| p.name.as_str()).collect();
        assert!(library_people.contains(&"Michael Ende"));
        assert!(library_people.contains(&"Gert Heidenreich"));

        // The first one asked about has the German text and the picture.
        let ids = library
            .people_due_for_lookup(
                &["wikipedia".to_string()],
                Utc::now() + chrono::Duration::days(31),
                10,
            )
            .await
            .expect("due");
        let first = ids
            .iter()
            .find(|p| p.name == asked[0].name)
            .expect("still there");
        let profiles = library
            .person_profiles(&first.contributor_id)
            .await
            .expect("profiles");
        assert_eq!(
            profiles[0].biography.as_ref().map(|b| b.text.as_str()),
            Some("Deutsch.")
        );
        assert!(profiles[0].picture.is_some());
        assert!(look_up_due_people(&library, &providers, Utc::now())
            .await
            .expect("batch")
            .is_none());
    }

    #[tokio::test]
    async fn a_provider_asking_to_slow_down_ends_the_batch() {
        let library = library().await;
        let wait = std::time::Duration::from_secs(60);
        let providers = Scripted::new([failing(Some(wait))]);
        let batch = look_up_due_people(&library, &providers, Utc::now())
            .await
            .expect("batch")
            .expect("people were due");
        assert_eq!((batch.asked, batch.failed), (1, 1));
        assert_eq!(batch.paused, Some(wait));
        // The other person stays due.
        assert_eq!(
            library
                .people_due_for_lookup(&["wikipedia".to_string()], Utc::now(), 10)
                .await
                .expect("due")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn a_failure_goes_on_to_the_next_person() {
        let library = library().await;
        let providers = Scripted::new([failing(None), unknown()]);
        let batch = look_up_due_people(&library, &providers, Utc::now())
            .await
            .expect("batch")
            .expect("people were due");
        assert_eq!((batch.asked, batch.failed, batch.none), (2, 1, 1));
        assert_eq!(batch.paused, None);
    }

    #[tokio::test]
    async fn a_provider_without_people_leaves_nobody_due() {
        let library = library().await;
        let providers = Scripted::new([]);
        let batch = look_up_due_people(&library, &providers, Utc::now())
            .await
            .expect("batch")
            .expect("people were due");
        assert_eq!((batch.asked, batch.none, batch.failed), (2, 2, 0));
        assert!(look_up_due_people(&library, &providers, Utc::now())
            .await
            .expect("batch")
            .is_none());
    }

    #[tokio::test]
    async fn only_the_providers_a_person_is_due_with_are_asked() {
        let library = library().await;
        let now = Utc::now();
        let mut providers = Scripted::new([failing(None), failing(None)]);
        providers.keys.insert(0, "audnexus".into());
        look_up_due_people(&library, &providers, now)
            .await
            .expect("batch")
            .expect("people were due");
        // The one that failed is asked again on its own.
        look_up_due_people(&library, &providers, now + chrono::Duration::minutes(6))
            .await
            .expect("batch")
            .expect("the failures are due");
        let both = vec!["audnexus".to_string(), "wikipedia".to_string()];
        let failed = vec!["wikipedia".to_string()];
        assert_eq!(
            *providers.called.lock().expect("lock"),
            [both.clone(), both, failed.clone(), failed]
        );
    }
}
