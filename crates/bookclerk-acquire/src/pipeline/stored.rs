//! What an acquire's destinations already hold of its edition, copy by
//! copy (`edition_copies`), what they are still owed, and how the owed
//! copies are written: found where they are, copied between destinations,
//! made from a stored copy, or downloaded.
//!
//! Every decision here is per output copy (the main output, each
//! `output.copies` entry, the safety-net `original`) and destination, so a
//! copy that failed is written again on its own and the copies beside it
//! stay as they are.

use bookclerk_config::{DestinationId, MultiDestinationMode, OutputCopy};
use bookclerk_library::{
    AcquireStatus, CopyLabel, CopyState, EditionCopy, FileRole, LibraryStore, ProbedAudioFile,
};

use super::{
    fallback_audio_ext, file_owner_of_request, planned_storage_key_for, record_status,
    request_for_destination, AcquireRequest, CopyOutcome, CopyResult, CopyTarget, CopyWhen,
    Filling,
};
use crate::destinations::{AcquireDestination, AcquireDestinations, StoreAccess};
use crate::error::Result;
use crate::own_copies::Companions;
use crate::reconcile::StorageIndex;

/// An edition's recorded copies on the destinations of one acquire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StoredCopies {
    /// The edition (`editions.id`); `None` when the title has no library
    /// row, so no copies are recorded for it.
    edition: Option<String>,
    /// The key the edition is recorded as acquired at; `None` while it is
    /// not acquired.
    primary: Option<String>,
    /// The destinations of the acquire's target set.
    destinations: Vec<DestinationId>,
    /// The edition's copies on those destinations; empty while it is not
    /// acquired.
    rows: Vec<EditionCopy>,
}

impl StoredCopies {
    /// The copies of a title with no library row: none are recorded.
    pub(super) fn untracked() -> Self {
        Self {
            edition: None,
            primary: None,
            destinations: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Reads the copies of `edition` on the destinations in `destinations`.
    ///
    /// Copies count only while the edition is acquired: a storage match that
    /// found the files gone marks the edition not acquired, and its copy rows
    /// must not then stand in for the files.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub(super) async fn read(
        library: &LibraryStore,
        edition: &str,
        destinations: &AcquireDestinations,
    ) -> Result<Self> {
        let ids: Vec<DestinationId> = destinations.items.iter().map(|d| d.id.clone()).collect();
        let acquired = library
            .edition_acquisition(edition)
            .await?
            .filter(|acquisition| acquisition.status == AcquireStatus::Acquired);
        let rows = match &acquired {
            Some(_) => library
                .copies_of_editions(&[edition.to_owned()])
                .await?
                .into_iter()
                .filter(|row| ids.iter().any(|id| id.as_str() == row.destination))
                .collect(),
            None => Vec::new(),
        };
        Ok(Self {
            edition: Some(edition.to_owned()),
            primary: acquired.and_then(|acquisition| acquisition.storage_key),
            destinations: ids,
            rows,
        })
    }

    /// These copies as a run that is `filling` destinations sees them: each
    /// copy it makes again ([`Filling::remakes`]) waits for an attempt.
    ///
    /// A destination none of whose writes ever succeeded counts as one with
    /// no copy at all, so a stored copy fills it as it fills a new
    /// destination. One whose rows name a copy only the store's delivery
    /// may bring (the `original`, or one language's) keeps them, and waits
    /// for that delivery ([`Self::owes_the_delivery`]).
    pub(super) fn owing(mut self, filling: Option<Filling>) -> Self {
        let Some(filling) = filling else {
            return self;
        };
        let from_any_copy = |row: &EditionCopy| {
            filling.remakes(row.state)
                && row.label.language().is_none()
                && row
                    .label
                    .copy()
                    .is_none_or(|copy| copy.format != bookclerk_config::CopyFormat::Original)
        };
        let kept: Vec<String> = self
            .rows
            .iter()
            .filter(|row| !from_any_copy(row))
            .map(|row| row.destination.clone())
            .collect();
        self.rows.retain(|row| kept.contains(&row.destination));
        for row in &mut self.rows {
            if filling.remakes(row.state) {
                row.state = CopyState::Pending;
            }
        }
        self
    }

    /// Whether no destination in the target set is owed anything: each
    /// holds a copy of the edition or one left alone until a forced
    /// acquire, and none waits for a retry. An untracked title counts as
    /// complete.
    pub(super) fn complete(&self) -> bool {
        self.edition.is_none()
            || (!self.rows.iter().any(|row| row.state == CopyState::Pending)
                && self.destinations.iter().all(|id| self.keeps(id)))
    }

    /// The edition whose copies these are; `None` for an untracked title.
    pub(super) fn edition(&self) -> Option<&str> {
        self.edition.as_deref()
    }

    /// The copies recorded on `destination`.
    fn on<'a>(&'a self, destination: &'a DestinationId) -> impl Iterator<Item = &'a EditionCopy> {
        self.rows
            .iter()
            .filter(|row| row.destination == destination.as_str())
    }

    /// Whether `destination` has a settled copy of the edition: one stored,
    /// or one left alone until a forced acquire. A copy it has no row for
    /// is then one the library did not make when the edition was acquired,
    /// and is not owed.
    fn keeps(&self, destination: &DestinationId) -> bool {
        self.on(destination)
            .any(|row| row.state != CopyState::Pending)
    }

    /// The rows of the copy `target` makes on `destination`, one per
    /// language when it is made once per language. A row that names no copy
    /// (an upload) stands for the main output (`main`).
    fn of_target<'a>(
        &'a self,
        target: &'a CopyTarget,
        main: Option<&'a OutputCopy>,
        destination: &'a DestinationId,
    ) -> impl Iterator<Item = &'a EditionCopy> {
        self.on(destination).filter(move |row| {
            row.label
                .copy()
                .or(main)
                .is_some_and(|copy| *copy == target.copy)
        })
    }

    /// True when `destination` is owed `target`'s copy and only the store's
    /// delivery can bring it. No stored copy, this node's or a library's,
    /// is known to keep every stream of the delivery (an M4B packaged from
    /// several parts keeps each part's first stream). That holds for:
    ///
    /// - a copy made only for some deliveries (the safety-net `original`)
    ///   that waits for a retry, or whose need is unknown because nothing
    ///   at all was stored there;
    /// - a copy made once per language (MP3, Opus), when the one that waits
    ///   names its language, or when the title's recorded files hold several
    ///   (`vary`, [`super::languages_vary`]).
    fn owes_the_delivery(
        &self,
        target: &CopyTarget,
        main: Option<&OutputCopy>,
        destination: &DestinationId,
        vary: bool,
    ) -> bool {
        let mut waiting = self
            .of_target(target, main, destination)
            .filter(|row| row.state == CopyState::Pending);
        match target.when {
            CopyWhen::SeveralStreams => {
                waiting.next().is_some()
                    || (!self.keeps(destination) && self.on(destination).next().is_some())
            }
            CopyWhen::Always => {
                crate::languages::holds_one_stream(target.copy.format)
                    && waiting.any(|row| vary || row.label.language().is_some())
            }
        }
    }

    /// [`super::languages_vary`] for the edition, read only when a copy
    /// waits for a retry (otherwise `false`: nothing is owed).
    ///
    /// # Errors
    ///
    /// Returns an error when the recorded files cannot be read.
    pub(super) async fn languages_vary(&self, library: &LibraryStore) -> Result<bool> {
        match &self.edition {
            Some(edition) if self.rows.iter().any(|row| row.state == CopyState::Pending) => Ok(
                super::languages_vary(&library.edition_audio_files(edition).await?),
            ),
            Some(_) | None => Ok(false),
        }
    }

    /// True when a copy this acquire writes is owed to a destination by the
    /// store's delivery alone ([`Self::owes_the_delivery`]), so no library's
    /// or stored copy may stand in for it.
    ///
    /// # Arguments
    ///
    /// * `copies` - The acquire's copies, limited to what it writes.
    /// * `req` - The acquire, with its primary destination's options.
    /// * `vary` - [`Self::languages_vary`].
    pub(super) fn needs_the_store(
        &self,
        copies: &[CopyTarget],
        req: &AcquireRequest,
        vary: bool,
    ) -> bool {
        let main = main_copy(req);
        copies.iter().any(|target| {
            target
                .written(req)
                .any(|dest| self.owes_the_delivery(target, main.as_ref(), &dest.id, vary))
        })
    }

    /// A copy the title can be recorded at among `present`: the main
    /// output's on the primary destination, else on another, else the copy
    /// the title is recorded at now, else any.
    pub(super) fn title_key(
        &self,
        present: &[HeldCopy],
        primary: &DestinationId,
    ) -> Option<String> {
        let key = |copy: &HeldCopy| copy.key.clone();
        main_key(present, primary).or_else(|| {
            present
                .iter()
                .find(|copy| self.primary.as_ref() == Some(&copy.key))
                .or(present.first())
                .map(key)
                .or_else(|| self.primary.clone())
        })
    }
}

/// The main output's key among `present`: on `primary` when it is there,
/// else on the first destination that holds it.
pub(super) fn main_key(present: &[HeldCopy], primary: &DestinationId) -> Option<String> {
    let mut main = present.iter().filter(|copy| copy.main);
    main.clone()
        .find(|copy| copy.destination == *primary)
        .or_else(|| main.next())
        .map(|copy| copy.key.clone())
}

/// The main output's copy of an acquire whose request has its primary
/// destination's options.
pub(super) fn main_copy(req: &AcquireRequest) -> Option<OutputCopy> {
    req.options.copies_to_make().into_iter().next()
}

/// One copy a destination holds, as a plan found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HeldCopy {
    /// The destination.
    pub(super) destination: DestinationId,
    /// Which copy it is.
    pub(super) label: CopyLabel,
    /// Its primary audio's key there.
    pub(super) key: String,
    /// Whether it is the main output's.
    pub(super) main: bool,
}

/// A [`CopyResult::Stored`] outcome for each copy in `present`.
pub(super) fn stored_outcomes(present: &[HeldCopy]) -> Vec<CopyOutcome> {
    present
        .iter()
        .map(|copy| {
            CopyOutcome::new(
                copy.destination.clone(),
                &copy.label,
                CopyResult::Stored {
                    key: copy.key.clone(),
                },
            )
        })
        .collect()
}

/// One destination an acquire of only what is owed writes a copy to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CopyWrite {
    /// The destination.
    pub(super) destination: DestinationId,
    /// The copies it is owed: one, or one per language that waits for a
    /// retry. Empty for a copy that is made only if the delivery turns out
    /// to need it.
    pub(super) owed: Vec<CopyLabel>,
    /// Languages of the copy that are settled there (stored, or left alone
    /// until a forced acquire) and not written again.
    pub(super) settled: Vec<String>,
}

/// What an acquire writes of each of its copies, in the copies' order.
pub(super) type CopyWrites = Vec<Vec<CopyWrite>>;

/// The destinations `writes` names, each once.
pub(super) fn written_destinations(writes: &CopyWrites) -> Vec<DestinationId> {
    let mut ids: Vec<DestinationId> = Vec::new();
    for write in writes.iter().flatten() {
        if !ids.contains(&write.destination) {
            ids.push(write.destination.clone());
        }
    }
    ids
}

/// How an acquire of a title some destination may already hold goes on.
#[derive(Debug)]
pub(super) enum ExistingPlan {
    /// No destination is owed anything: skip the acquire.
    Skip {
        /// The key the title is acquired at.
        primary_key: String,
        /// Each copy found on a destination.
        present: Vec<HeldCopy>,
    },
    /// Copy the main output's one file from a destination that holds it to
    /// those that are owed it (no store fetch).
    SyncMissing {
        /// The key the title is acquired at.
        primary_key: String,
        /// The copy that is read.
        source: HeldCopy,
        /// Destinations owed the main output, with the planned key there.
        missing: Vec<(DestinationId, String)>,
        /// Each copy found on a destination.
        present: Vec<HeldCopy>,
    },
    /// Make the owed copies through the acquire pipeline, taking the files
    /// from a destination that stores them before the store (copy sources
    /// ADR): what a copy between destinations cannot move (parts, another
    /// copy, the store's catalog record) is made here from the stored copy.
    FillFromStored {
        /// What to write.
        writes: CopyWrites,
        /// Each copy found on a destination; the files are read from the
        /// main output's, in order.
        present: Vec<HeldCopy>,
        /// The main output's primary audio key (on the primary destination
        /// where that holds it), which names the stored copy to read on
        /// every holder.
        primary_key: String,
        /// What a destination written wants beside the audio (the store's
        /// catalog record, the cover): a stored copy is taken only from a
        /// holder that still stores it, else the title is downloaded.
        wants: Companions,
    },
    /// Run the full acquire pipeline.
    Fetch {
        /// What to write; `None` writes every copy everywhere.
        writes: Option<CopyWrites>,
        /// Each copy found on a destination (empty when the fetch rewrites
        /// them).
        present: Vec<HeldCopy>,
    },
}

/// What one destination holds and is owed of one copy.
#[derive(Debug, Default)]
struct Standing {
    /// The copy's files found there, one per language when it is made once
    /// per language.
    present: Vec<HeldCopy>,
    /// Whether the copy failed for good or went missing: it is left alone
    /// until a forced acquire.
    held: bool,
    /// What is to be written there.
    write: Option<CopyWrite>,
}

/// Looks for each copy an acquire makes on each of its destinations.
struct Survey<'a> {
    /// The library.
    library: &'a LibraryStore,
    /// The acquire, with its primary destination's options.
    req: &'a AcquireRequest,
    /// The acquire's copies.
    copies: &'a [CopyTarget],
    /// The edition's recorded copies.
    stored: &'a StoredCopies,
    /// The main output's copy.
    main: Option<OutputCopy>,
    /// The edition's recorded audio files, each naming its copy; empty for
    /// an untracked title.
    recorded: Vec<ProbedAudioFile>,
    /// Whether the title's recorded files hold several languages, while a
    /// copy waits for a retry ([`super::languages_vary`]).
    vary: bool,
    /// The run's storage index, when it has one to search.
    index: Option<&'a StorageIndex>,
    /// Whether a destination that cannot be searched fails the acquire: it
    /// is the only one.
    alone: bool,
}

impl Survey<'_> {
    /// What `dest` holds and is owed of `target`'s copy.
    ///
    /// # Errors
    ///
    /// Returns an error when the only destination cannot be searched.
    async fn standing(&self, target: &CopyTarget, dest: &AcquireDestination) -> Result<Standing> {
        let is_main = self.main.as_ref() == Some(&target.copy);
        let keeps = self.stored.keeps(&dest.id);
        let mut standing = Standing::default();
        // The copies to write again, and the languages that are settled.
        let mut owed: Vec<CopyLabel> = Vec::new();
        let mut settled: Vec<String> = Vec::new();
        let mut rows = 0usize;
        for row in self.stored.of_target(target, self.main.as_ref(), &dest.id) {
            rows += 1;
            let label = CopyLabel::new(Some(target.copy.clone()), row.label.language());
            let there = match (row.state, &row.storage_key) {
                (CopyState::Stored, Some(key)) => {
                    matches!(dest.backend.exists(key).await, Ok(true)).then(|| key.clone())
                }
                (CopyState::Stored | CopyState::Pending, _) => None,
                (CopyState::Failed | CopyState::Missing, _) => {
                    standing.held = true;
                    settled.extend(label.language().map(ToOwned::to_owned));
                    continue;
                }
            };
            match there {
                Some(key) => {
                    settled.extend(label.language().map(ToOwned::to_owned));
                    standing.present.push(HeldCopy {
                        destination: dest.id.clone(),
                        label,
                        key,
                        main: is_main,
                    });
                }
                None if row.state == CopyState::Stored && target.when != CopyWhen::Always => {
                    // Only the delivery it was kept from had what it held.
                }
                None => owed.push(label),
            }
        }
        let own = CopyLabel::new(Some(target.copy.clone()), None);
        let by_store =
            self.stored
                .owes_the_delivery(target, self.main.as_ref(), &dest.id, self.vary);
        if rows == 0 {
            match target.when {
                CopyWhen::Always if !keeps => owed.push(own),
                CopyWhen::SeveralStreams if by_store => owed.push(own),
                CopyWhen::SeveralStreams if !keeps => {
                    standing.write = Some(CopyWrite {
                        destination: dest.id.clone(),
                        owed,
                        settled,
                    });
                    return Ok(standing);
                }
                CopyWhen::Always | CopyWhen::SeveralStreams => {}
            }
        }
        if owed.is_empty() {
            return Ok(standing);
        }
        // One language's file found where another's is owed says nothing of
        // the one owed.
        let several = target.when == CopyWhen::Always && (by_store || !settled.is_empty());
        // Nor does one chapter's file say that the others are there. A fill
        // sees no row where every copy failed (`StoredCopies::owing`).
        let split = target.copy.format == bookclerk_config::CopyFormat::Mp3Chapters
            && (rows > 0 || self.req.filling.is_some());
        if several || split {
            tracing::info!(
                asin = %self.req.asin,
                destination = %dest.id,
                copy = %target.copy,
                "a copy in several files may be incomplete; making it again"
            );
        } else {
            let found = if is_main {
                self.main_file(dest).await?.map(|key| (key, None))
            } else {
                self.copy_file(target, dest).await
            };
            if let Some((key, language)) = found {
                standing.present.push(HeldCopy {
                    destination: dest.id.clone(),
                    label: CopyLabel::new(Some(target.copy.clone()), language.as_deref()),
                    key,
                    main: is_main,
                });
                return Ok(standing);
            }
            tracing::info!(
                asin = %self.req.asin,
                destination = %dest.id,
                copy = %target.copy,
                "a copy the destination receives is missing; making it again"
            );
        }
        standing.write = Some(CopyWrite {
            destination: dest.id.clone(),
            owed,
            settled,
        });
        Ok(standing)
    }

    /// The main output's file on `dest`, found by its name or its record.
    /// A file recorded as another copy the library makes is not it.
    ///
    /// # Errors
    ///
    /// Returns an error when the only destination cannot be searched. Any
    /// other one that cannot is unavailable: it is treated as lacking the
    /// title, so the write to it fails on its own and is retried.
    async fn main_file(&self, dest: &AcquireDestination) -> Result<Option<String>> {
        let dest_req = request_for_destination(self.req, dest);
        let owned_index;
        let lookup = match self.index {
            Some(index) if self.alone || index.is_named() => index,
            None if self.alone => {
                owned_index = StorageIndex::from_storage(dest.backend.as_ref()).await?;
                &owned_index
            }
            Some(_) | None => {
                owned_index = StorageIndex::default();
                &owned_index
            }
        };
        let found = match lookup
            .existing_on_destination(dest, self.library, &dest_req)
            .await
        {
            Ok(found) => found,
            Err(err) if self.alone => return Err(err),
            Err(err) => {
                tracing::warn!(
                    destination = %dest.id,
                    error = %err,
                    "destination unavailable while checking for the title"
                );
                None
            }
        };
        Ok(found.filter(|key| {
            !self.recorded.iter().any(|file| {
                file.destination == dest.id.as_str()
                    && file.storage_key == *key
                    && file.copy != self.main
                    && self
                        .copies
                        .iter()
                        .any(|target| file.copy.as_ref() == Some(&target.copy))
            })
        }))
    }

    /// The file of `target`'s copy on `dest`, with the language it is
    /// recorded in: an audio file recorded for the copy that is still
    /// there, or, for an untracked title or a file recorded before copies
    /// were named, the one at its planned key. A destination that cannot
    /// answer lacks it, so the write there fails or succeeds on its own.
    async fn copy_file(
        &self,
        target: &CopyTarget,
        dest: &AcquireDestination,
    ) -> Option<(String, Option<String>)> {
        for file in self.recorded.iter().filter(|file| {
            file.destination == dest.id.as_str()
                && file.role == FileRole::Audio
                && file.copy.as_ref() == Some(&target.copy)
        }) {
            if matches!(dest.backend.exists(&file.storage_key).await, Ok(true)) {
                return Some((file.storage_key.clone(), file.copy_language.clone()));
            }
        }
        let copy_dest = target.destinations.destination(&dest.id)?;
        let copy_req = request_for_destination(self.req, copy_dest);
        let ext = fallback_audio_ext(&copy_req.options);
        let key = planned_storage_key_for(self.library, &copy_req, ext).await;
        matches!(dest.backend.exists(&key).await, Ok(true)).then_some((key, None))
    }

    /// Whether the main output on `destination` is at most one audio file,
    /// so a copy of its primary key copies all of its audio.
    fn single_file(&self, destination: &DestinationId) -> bool {
        self.recorded
            .iter()
            .filter(|file| {
                file.destination == destination.as_str()
                    && (file.copy.is_none() || file.copy == self.main)
            })
            .count()
            <= 1
    }
}

/// Looks for every copy an acquire makes on every destination that
/// receives it, and chooses how to write the ones that are owed.
///
/// A copy is owed to a destination when it waits for a retry there, when
/// its file is gone, or when the destination holds nothing of the edition
/// at all. One the destination has no record of beside a stored copy is
/// not: the library did not make it when the edition was acquired.
///
/// `records_alone` says whether the store hands back its records of a
/// title without the audio
/// ([`bookclerk_source::ContentSource::answers_store_records`]).
///
/// # Errors
///
/// Returns an error when a read fails or the only destination cannot be
/// searched.
pub(super) async fn plan_existing_destinations(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    index: Option<&StorageIndex>,
    stored: &StoredCopies,
    records_alone: bool,
) -> Result<ExistingPlan> {
    let survey = Survey {
        library,
        req,
        copies,
        stored,
        main: main_copy(req),
        recorded: match stored.edition() {
            Some(edition) => library.edition_audio_files(edition).await?,
            None => Vec::new(),
        },
        vary: stored.languages_vary(library).await?,
        index,
        alone: destinations.len() == 1,
    };
    let mut present: Vec<HeldCopy> = Vec::new();
    let mut writes: CopyWrites = vec![Vec::new(); copies.len()];
    // A copy that failed for good is neither checked nor written: it waits
    // for a forced acquire.
    let mut held = false;
    for dest in &destinations.items {
        let mut here: Vec<(usize, CopyWrite)> = Vec::new();
        // A fill that asks no store leaves a copy only the store's delivery
        // can bring as it is, so it does not keep the others from being made.
        let out_of_reach = |target: &CopyTarget| {
            req.filling.is_some()
                && destinations.store == StoreAccess::NotThisRun
                && stored.owes_the_delivery(target, survey.main.as_ref(), &dest.id, survey.vary)
        };
        for (at, target) in copies.iter().enumerate() {
            if target.destinations.destination(&dest.id).is_none() {
                continue;
            }
            let standing = survey.standing(target, dest).await?;
            held |= standing.held;
            present.extend(standing.present);
            match standing.write {
                Some(_) if out_of_reach(target) => held = true,
                Some(write) => here.push((at, write)),
                None => {}
            }
        }
        // A copy made only if the delivery needs it brings no delivery on.
        if here.iter().any(|(_, write)| !write.owed.is_empty()) {
            for (at, write) in here {
                writes[at].push(write);
            }
        }
    }
    // A copy stored in a form the library makes no more (an older output
    // format) still holds the title there. A fill may copy the main output
    // from a destination that no longer receives it, too.
    for row in stored.rows.iter().filter(|row| {
        row.state == CopyState::Stored
            && !copies.iter().any(|target| {
                row.label.copy().or(survey.main.as_ref()) == Some(&target.copy)
                    && target
                        .destinations
                        .items
                        .iter()
                        .any(|dest| dest.id.as_str() == row.destination)
            })
    }) {
        let dest = destinations
            .items
            .iter()
            .find(|dest| dest.id.as_str() == row.destination);
        let (Some(dest), Some(key)) = (dest, &row.storage_key) else {
            continue;
        };
        if matches!(dest.backend.exists(key).await, Ok(true)) {
            present.push(HeldCopy {
                destination: dest.id.clone(),
                label: row.label.clone(),
                key: key.clone(),
                main: req.filling.is_some()
                    && row.label.copy().or(survey.main.as_ref()) == survey.main.as_ref(),
            });
        }
    }

    let owed = written_destinations(&writes);
    if owed.is_empty() {
        return Ok(ExistingPlan::Skip {
            primary_key: stored
                .title_key(&present, &destinations.primary)
                .unwrap_or_default(),
            present,
        });
    }
    if present.is_empty() {
        // Everything is written, or only what is owed when some copies are
        // held.
        return Ok(ExistingPlan::Fetch {
            writes: held.then_some(writes),
            present,
        });
    }
    // The setting is about destinations that lack the title: a copy owed
    // beside another one the destination holds never rewrites the others.
    let lacking = owed
        .iter()
        .any(|id| present.iter().all(|copy| copy.destination != *id));
    match destinations.multi_destination {
        MultiDestinationMode::RefetchAll if lacking => Ok(ExistingPlan::Fetch {
            writes: held.then(|| all_but_held(copies, stored, survey.main.as_ref())),
            present: Vec::new(),
        }),
        MultiDestinationMode::RefetchAll | MultiDestinationMode::RefetchMissing => {
            Ok(ExistingPlan::Fetch {
                writes: Some(writes),
                present,
            })
        }
        MultiDestinationMode::SyncMissing => {
            sync_missing(&survey, destinations, writes, present, records_alone).await
        }
    }
}

/// What a fetch that rewrites everything writes when some copies are held:
/// every copy everywhere but those.
fn all_but_held(
    copies: &[CopyTarget],
    stored: &StoredCopies,
    main: Option<&OutputCopy>,
) -> CopyWrites {
    copies
        .iter()
        .map(|target| {
            target
                .destinations
                .items
                .iter()
                .filter_map(|dest| {
                    let mut settled = Vec::new();
                    for row in stored.of_target(target, main, &dest.id) {
                        match row.state {
                            CopyState::Failed | CopyState::Missing => match row.label.language() {
                                Some(language) => settled.push(language.to_owned()),
                                None => return None,
                            },
                            CopyState::Stored | CopyState::Pending => {}
                        }
                    }
                    Some(CopyWrite {
                        destination: dest.id.clone(),
                        owed: vec![CopyLabel::new(Some(target.copy.clone()), None)],
                        settled,
                    })
                })
                .collect()
        })
        .collect()
}

/// The plan of `multi_destination = "sync_missing"`: the owed copies are
/// brought from what the destinations hold wherever that has all of it.
///
/// With `records_alone`, the store hands back its records of a title
/// without the audio, so clips and a catalog record no stored copy has do
/// not make the title be downloaded: they are asked for once the copies
/// are made ([`super::records_after_copies`]).
///
/// # Errors
///
/// Returns an error when a read fails.
async fn sync_missing(
    survey: &Survey<'_>,
    destinations: &AcquireDestinations,
    writes: CopyWrites,
    present: Vec<HeldCopy>,
    records_alone: bool,
) -> Result<ExistingPlan> {
    let owed = written_destinations(&writes);
    // Whether a destination that is owed a copy has the option on.
    let keeps = |option: fn(&bookclerk_source::DownloadOptions) -> bool| {
        owed.iter().any(|id| {
            destinations
                .destination(id)
                .is_some_and(|dest| option(&dest.options))
        })
    };
    // Clips and bookmarks come only from the store, never from a copy, and
    // so does a copy that only the store's delivery can bring, unless the
    // store will never deliver again.
    let by_store = (!records_alone && keeps(|options| options.download_clips_bookmarks))
        || (destinations.store != StoreAccess::Ended
            && survey.copies.iter().zip(&writes).any(|(target, writes)| {
                writes.iter().any(|write| {
                    !write.owed.is_empty()
                        && survey.stored.owes_the_delivery(
                            target,
                            survey.main.as_ref(),
                            &write.destination,
                            survey.vary,
                        )
                })
            }));
    let primary_key = main_key(&present, &destinations.primary);
    let source = present.iter().find(|copy| copy.main).cloned();
    // With no holder of the main output, no stored copy can stand in for
    // the store's files.
    let (Some(primary_key), Some(source), false) = (primary_key, source, by_store) else {
        return Ok(ExistingPlan::Fetch {
            writes: Some(writes),
            present,
        });
    };
    let wants_record = keeps(|options| options.save_metadata_json);
    let wants_cover = keeps(|options| options.download_cover);
    // A copy between destinations moves one file of the main output: any
    // other copy, a main output in several files and the store's catalog
    // record go through the pipeline from the stored copy instead.
    let main_only = survey.copies.iter().zip(&writes).all(|(target, writes)| {
        survey.main.as_ref() == Some(&target.copy) || writes.iter().all(|w| w.owed.is_empty())
    });
    // Such a copy brings no cover. A destination that also keeps clips
    // always got both from the store.
    let wants_cover_too = wants_cover && keeps(|options| options.download_clips_bookmarks);
    if main_only && !wants_record && !wants_cover_too && survey.single_file(&source.destination) {
        let ext = source.key.rsplit_once('.').map_or("m4b", |(_, ext)| ext);
        let mut missing: Vec<(DestinationId, String)> = Vec::new();
        for id in owed {
            let Some(dest) = destinations.destination(&id) else {
                continue;
            };
            let dest_req = request_for_destination(survey.req, dest);
            let key = planned_storage_key_for(survey.library, &dest_req, ext).await;
            missing.push((id, key));
        }
        return Ok(ExistingPlan::SyncMissing {
            primary_key,
            source,
            missing,
            present,
        });
    }
    let wants = match destinations.store {
        StoreAccess::NotThisRun | StoreAccess::Ended => Some(Companions {
            record: wants_record,
            cover: wants_cover,
        }),
        // Nor can a stored copy stand in when no holder stores what the
        // destinations want beside the audio, while the store can still be
        // asked for it.
        StoreAccess::Open => {
            let all = stored_companions(survey, &present, &primary_key, wants_record, wants_cover)
                .await?;
            match all {
                // The store is asked for the record alone.
                None if wants_record && records_alone => {
                    stored_companions(survey, &present, &primary_key, false, wants_cover).await?
                }
                all => all,
            }
        }
    };
    Ok(match wants {
        Some(wants) => ExistingPlan::FillFromStored {
            writes,
            present,
            primary_key,
            wants,
        },
        None => ExistingPlan::Fetch {
            writes: Some(writes),
            present,
        },
    })
}

/// What a copy made from the stored main output (in `present`, named by
/// `primary_key`) must get from it beside the audio, when one holder stores
/// all of it.
///
/// That is the store's catalog record when `record`, and the cover when
/// `cover` (a destination written keeps it). Neither a holder's settings
/// nor its missing cover shows the store has none, so a cover no holder
/// stores is asked of the store.
///
/// # Returns
///
/// `None` when no single holder records everything needed, so the title is
/// downloaded instead.
///
/// # Errors
///
/// Returns an error when the read fails.
async fn stored_companions(
    survey: &Survey<'_>,
    present: &[HeldCopy],
    primary_key: &str,
    record: bool,
    cover: bool,
) -> Result<Option<Companions>> {
    if !record && !cover {
        return Ok(Some(Companions::default()));
    }
    let Some(owner) = file_owner_of_request(survey.library, survey.req).await? else {
        return Ok(None);
    };
    let wants = Companions { record, cover };
    for holder in present.iter().filter(|copy| copy.main) {
        let files = bookclerk_control_plane::stored_copy_files(
            survey.library,
            owner.id(),
            holder.destination.as_str(),
            primary_key,
        )
        .await?
        .unwrap_or_default();
        let met = wants.met_by(
            files
                .iter()
                .any(|file| Companions::is_record(file.role, &file.name)),
            files.iter().any(|file| file.role == FileRole::Cover),
        );
        if met {
            return Ok(Some(wants));
        }
    }
    Ok(None)
}

/// Records an acquire's copy outcomes ([`record_outcomes`]), then marks the
/// title acquired at `primary_key`.
///
/// The copies go first: a release of the edition whose last copies were
/// going missing at the same moment decides in its own batch that no
/// stored copy remains, so it either sees these copies and keeps the
/// edition acquired, or runs before them and is then overwritten by the
/// acquired state written here (#1240).
///
/// # Arguments
///
/// * `primary_key` - The key the title is acquired at.
/// * `outcomes` - What each destination ended up with.
/// * `made` - As for [`record_outcomes`].
///
/// # Errors
///
/// Returns an error when a write fails.
pub(super) async fn record_acquired(
    library: &LibraryStore,
    req: &AcquireRequest,
    stored: &StoredCopies,
    copies: &[CopyTarget],
    primary_key: &str,
    outcomes: &[CopyOutcome],
    made: bool,
) -> Result<()> {
    record_outcomes(library, req, stored, copies, outcomes, made).await?;
    record_status(
        library,
        req,
        AcquireStatus::Acquired,
        Some(primary_key),
        None,
    )
    .await?;
    Ok(())
}

/// Records an acquire's copy outcomes for a title with a library edition
/// ([`record_copies`]), and forgets the rows they supersede
/// ([`superseded`]), so a copy the library no longer makes is not retried
/// for good.
///
/// A run that only fills destinations records the copies it stored and no
/// failure ([`AcquireRequest::filling`]). It forgets rows only on a
/// destination where it stored something and nothing failed, so a copy that
/// waited for its retry before the run still does after a failed one.
///
/// # Arguments
///
/// * `copies` - The acquire's copies, limited to what it wrote.
/// * `outcomes` - What each destination ended up with.
/// * `made` - Whether the acquire made its copies from a delivery, so one
///   with no outcome is one the delivery did not have.
///
/// # Errors
///
/// Returns an error when a write fails.
pub(super) async fn record_outcomes(
    library: &LibraryStore,
    req: &AcquireRequest,
    stored: &StoredCopies,
    copies: &[CopyTarget],
    outcomes: &[CopyOutcome],
    made: bool,
) -> Result<()> {
    let Some(edition) = stored.edition() else {
        return Ok(());
    };
    if req.filling.is_some() {
        let made: Vec<CopyOutcome> = outcomes
            .iter()
            .filter(|outcome| matches!(outcome.result, CopyResult::Stored { .. }))
            .cloned()
            .collect();
        if made.is_empty() {
            return Ok(());
        }
        record_copies(library, edition, &made).await?;
    } else {
        record_copies(library, edition, outcomes).await?;
    }
    let settled = |destination: &str| {
        let mut here = outcomes
            .iter()
            .filter(|outcome| outcome.destination.as_str() == destination)
            .peekable();
        here.peek().is_some()
            && here.all(|outcome| matches!(outcome.result, CopyResult::Stored { .. }))
    };
    let main = main_copy(req);
    for row in library.copies_of_editions(&[edition.to_owned()]).await? {
        if req.filling.is_some() && !settled(&row.destination) {
            continue;
        }
        if superseded(&row, req, stored, copies, main.as_ref(), outcomes, made) {
            library.forget_copy(&row).await?;
        }
    }
    Ok(())
}

/// Whether `row` says nothing any more once an acquire ended with
/// `outcomes`:
///
/// - a row that names no copy, once the main output is recorded beside it;
/// - a retry of a copy the destination no longer receives, which nothing
///   would ever make;
/// - the title's earlier main copy in a form the library no longer makes,
///   once the main output is stored there at another key;
/// - a copy the acquire made anew (`made`) that the delivery turned out not
///   to have: another language, or a copy it did not need. One left alone
///   stays unless the acquire was forced.
fn superseded(
    row: &EditionCopy,
    req: &AcquireRequest,
    stored: &StoredCopies,
    copies: &[CopyTarget],
    main: Option<&OutputCopy>,
    outcomes: &[CopyOutcome],
    made: bool,
) -> bool {
    let Some(id) = stored
        .destinations
        .iter()
        .find(|id| id.as_str() == row.destination)
    else {
        return false;
    };
    let main_here = outcomes
        .iter()
        .filter(|outcome| outcome.destination == *id && outcome.copy.as_ref() == main)
        .fold(None, |known, outcome| match (&outcome.result, known) {
            (CopyResult::Stored { .. }, _) | (_, Some(true)) => Some(true),
            (CopyResult::Failed { .. }, _) => Some(false),
        });
    let received = |copy: &OutputCopy| {
        copies
            .iter()
            .find(|target| target.copy == *copy && target.destinations.destination(id).is_some())
    };
    let waits = row.state == CopyState::Pending;
    let Some(copy) = row.label.copy() else {
        return match main_here {
            Some(stored) => stored || waits,
            None => waits && main.and_then(received).is_none(),
        };
    };
    match received(copy) {
        None => {
            waits
                || (row.state == CopyState::Stored
                    && Some(copy) != main
                    && main_here == Some(true)
                    && row.storage_key.is_some()
                    && row.storage_key == stored.primary)
        }
        Some(target) => {
            made && row.state != CopyState::Stored
                && (waits || req.force)
                && target.written(req).any(|dest| dest.id == *id)
                && !outcomes
                    .iter()
                    .any(|outcome| outcome.destination == *id && outcome.label() == row.label)
        }
    }
}

/// Records each outcome as `edition`'s copy on its destination: stored with
/// its key, or pending with the error and a retry delay.
///
/// # Errors
///
/// Returns an error when a write fails.
pub(super) async fn record_copies(
    library: &LibraryStore,
    edition: &str,
    outcomes: &[CopyOutcome],
) -> Result<()> {
    let now = chrono::Utc::now();
    for outcome in outcomes {
        let destination = outcome.destination.as_str();
        let label = outcome.label();
        match &outcome.result {
            CopyResult::Stored { key } => {
                library
                    .set_copy_stored(edition, destination, &label, key)
                    .await?;
            }
            CopyResult::Failed { error } => {
                let state = library
                    .set_copy_pending(edition, destination, &label, error, now)
                    .await?;
                tracing::warn!(
                    edition,
                    destination,
                    copy = %label,
                    state = state.as_str(),
                    %error,
                    "a destination's copy failed"
                );
            }
        }
    }
    Ok(())
}
