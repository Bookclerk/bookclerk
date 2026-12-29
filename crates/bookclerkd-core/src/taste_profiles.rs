//! The taste profiles a node keeps for the subjects asked about lately
//! ([`ProfileCache`], held by [`crate::work_vectors::WorkVectors`]). The
//! taste radar that reads and fills it lives in the daemon.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

use bookclerk_discover::{SemanticProfile, StoredProfile};
use bookclerk_library::{TasteGeneration, VectorSpace};
use tokio::sync::Mutex;

use crate::work_vectors::WorkMatrix;

/// Subjects whose profiles are kept with the titles of their works.
const PROFILE_CACHE_ENTRIES: usize = 32;

/// One subject's profile as this node reads it: with the matrix its
/// works' vectors are looked up in and the titles of those works.
#[doc(hidden)]
pub struct KeptProfile {
    /// The subject's key.
    pub subject: String,
    /// The importance the profile's axes were weighed by
    /// ([`weighing_key`]), or `None` for the profile as stored: the radar
    /// shows raw fit, a search orders by the weighed one.
    pub weighing: Option<String>,
    /// The matrix the works were read against. A rebuilt matrix (new
    /// vectors, another space, another library store) is another `Arc`.
    pub matrix: Arc<WorkMatrix>,
    /// The profile.
    pub profile: SemanticProfile,
    /// The title of each work on an axis that has a vector in `matrix`.
    pub titles: HashMap<String, String>,
    /// The fit of every work of `matrix` that has one, once a list was
    /// ordered or filtered by it ([`Self::work_fits`]).
    pub work_fits: OnceLock<HashMap<String, f32>>,
    /// Every genre path each of those works carries
    /// ([`bookclerk_discover::genre_paths`]): what a radar matches the
    /// book's genres against.
    pub genres: HashMap<String, Vec<String>>,
    /// The narrowest genre path of each ladder of each of those works
    /// ([`bookclerk_discover::narrowest_genres`]): the genres a taste
    /// work is shared out by, read from its ladders as a book's are.
    pub narrowest: HashMap<String, Vec<String>>,
    /// How much of the taste each interest holds, in the profile's axis
    /// order, with each work shared out over the interests as a radar
    /// shares a book out: by how well it fits each and the genres it
    /// shares with each. Worked out by the first radar that reads the
    /// profile, and kept with it.
    pub taste_parts: OnceLock<Vec<f64>>,
}

impl KeptProfile {
    /// How well a vector of `space` fits the taste as a whole
    /// ([`bookclerk_discover::BookFit::aggregate`]).
    ///
    /// # Returns
    ///
    /// `None` when the vector cannot be measured against the profile
    /// (another space, another length) or the profile has no axes: the
    /// fit is then unknown, not zero.
    pub fn fit(&self, space: &VectorSpace, vector: &[f32]) -> Option<f32> {
        if self.profile.axes.is_empty() {
            return None;
        }
        self.profile
            .fit(space, vector)
            .ok()
            .map(|fit| fit.aggregate)
    }

    /// How well a library work fits the taste as a whole, read from the
    /// work's own vector in `matrix`. A work that is part of the taste is
    /// measured without its own share
    /// ([`SemanticProfile::fit_known_stamped`]).
    ///
    /// # Returns
    ///
    /// `None` when the fit is unknown: the work has no vector here, was
    /// embedded again since the profile was built, or the profile has no
    /// axes.
    pub fn work_fit(&self, work_id: &str) -> Option<f32> {
        if let Some(fits) = self.work_fits.get() {
            return fits.get(work_id).copied();
        }
        self.measure_work(work_id)
    }

    /// The fit of every work of `matrix` whose fit is known, by work id.
    /// Measured once and then kept with the profile.
    ///
    /// The first call measures the whole library, which takes long enough
    /// to be kept off an async worker thread.
    pub fn work_fits(&self) -> &HashMap<String, f32> {
        self.work_fits.get_or_init(|| {
            self.matrix
                .work_ids()
                .filter_map(|id| Some((id.to_string(), self.measure_work(id)?)))
                .collect()
        })
    }

    /// [`Self::work_fit`], measured now.
    fn measure_work(&self, work_id: &str) -> Option<f32> {
        if self.profile.axes.is_empty() {
            return None;
        }
        let vector = self.matrix.vector_of(work_id)?;
        let stamp = self.matrix.stamp_of(work_id)?;
        self.profile
            .fit_known_stamped(self.matrix.space(), vector, work_id, stamp)
            .ok()
            .map(|fit| fit.aggregate)
    }

    /// Names everything the fits of this profile are read from: its
    /// revision, how it is weighed and which vectors it is measured
    /// against. Two reads of a list with the same key show the same fits.
    pub fn fits_key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.profile.revision,
            self.weighing.as_deref().unwrap_or_default(),
            self.matrix.generation()
        )
    }

    /// The space the profile's vectors belong to, as a library space.
    pub fn space(&self) -> VectorSpace {
        VectorSpace {
            model: self.profile.space.model.clone(),
            revision: self.profile.space.revision.clone(),
            packs: self.profile.space.packs.clone(),
        }
    }
}

/// What a [`KeptProfile`] holds of one work, with the vector it was read
/// beside.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct WorkLine {
    /// The stamp of the work's vector ([`WorkMatrix::stamp_of`]) when the
    /// rest was read. A work is embedded again when its text changes, so
    /// the rest holds while the stamp does.
    pub stamp: String,
    /// The work's title.
    pub title: String,
    /// See [`KeptProfile::genres`]; empty for a work without genres.
    pub genres: Vec<String>,
    /// See [`KeptProfile::narrowest`]; empty for a work without genres.
    pub narrowest: Vec<String>,
}

/// What was read of the works on one subject's profile, by work id.
#[doc(hidden)]
pub type WorkLines = HashMap<String, WorkLine>;

/// The profiles of the subjects asked about lately, oldest first.
#[derive(Default)]
#[doc(hidden)]
pub struct ProfileCache {
    /// The kept profiles.
    kept: Mutex<VecDeque<Arc<KeptProfile>>>,
    /// The stored tastes read lately as decoded, by the generation they
    /// were read from. A generation never changes, so an entry is right
    /// for as long as the subject's pointer names it.
    stored: Mutex<VecDeque<(TasteGeneration, Arc<StoredProfile>)>>,
    /// What was read of the works on each subject's profile, with the
    /// profile's revision. It outlives the matrix the profile was read
    /// against, so a rebuilt matrix costs a read of the works whose vectors
    /// changed, not of all of them. A taste built again reads all of them
    /// again: genres can change without a new vector.
    lines: Mutex<VecDeque<(String, String, Arc<WorkLines>)>>,
    /// Who is reading a subject's works for a new entry in `kept`, by
    /// subject: a page asks for one profile several times at once, and the
    /// others wait for the first to keep it.
    reading: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl ProfileCache {
    /// Forgets every subject's profile.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn clear(&self) {
        self.kept.lock().await.clear();
        self.stored.lock().await.clear();
        self.lines.lock().await.clear();
    }

    /// The stored taste kept for `generation`.
    pub async fn stored(&self, generation: &TasteGeneration) -> Option<Arc<StoredProfile>> {
        self.stored
            .lock()
            .await
            .iter()
            .find(|(of, _)| of == generation)
            .map(|(_, stored)| Arc::clone(stored))
    }

    /// Keeps `stored` as what `generation` holds, forgetting the oldest
    /// beyond [`PROFILE_CACHE_ENTRIES`].
    pub async fn keep_stored(&self, generation: TasteGeneration, stored: Arc<StoredProfile>) {
        let mut kept = self.stored.lock().await;
        kept.retain(|(of, _)| *of != generation);
        while kept.len() >= PROFILE_CACHE_ENTRIES {
            kept.pop_front();
        }
        kept.push_back((generation, stored));
    }

    /// The lock a reader of `subject`'s works holds until it has kept the
    /// profile. Whoever gets it looks at [`Self::get`] again first.
    pub fn reading(&self, subject: &str) -> Arc<Mutex<()>> {
        let mut reading = self
            .reading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A lock only this table holds has no reader and none waiting.
        reading.retain(|_, lock| Arc::strong_count(lock) > 1);
        Arc::clone(reading.entry(subject.to_owned()).or_default())
    }

    /// What was last read of the works on `subject`'s profile of
    /// `revision`, by work id.
    pub async fn lines(&self, subject: &str, revision: &str) -> Option<Arc<WorkLines>> {
        self.lines
            .lock()
            .await
            .iter()
            .find(|(of, read_for, _)| of == subject && read_for == revision)
            .map(|(_, _, lines)| Arc::clone(lines))
    }

    /// Keeps `lines` as what was last read of the works on `subject`'s
    /// profile of `revision`, forgetting the oldest beyond [`PROFILE_CACHE_ENTRIES`].
    pub async fn keep_lines(&self, subject: &str, revision: &str, lines: WorkLines) {
        let mut kept = self.lines.lock().await;
        kept.retain(|(of, _, _)| of != subject);
        while kept.len() >= PROFILE_CACHE_ENTRIES {
            kept.pop_front();
        }
        kept.push_back((subject.to_owned(), revision.to_owned(), Arc::new(lines)));
    }

    /// The profile kept for `subject`, when it is `revision` read
    /// against `matrix`.
    pub async fn get(
        &self,
        subject: &str,
        weighing: Option<&str>,
        revision: &str,
        matrix: &Arc<WorkMatrix>,
    ) -> Option<Arc<KeptProfile>> {
        self.kept
            .lock()
            .await
            .iter()
            .find(|kept| {
                kept.subject == subject
                    && kept.weighing.as_deref() == weighing
                    && kept.profile.revision == revision
                    && kept.matrix.generation() == matrix.generation()
            })
            .cloned()
    }

    /// Keeps `profile` in place of the subject's earlier one of the same
    /// weighing, forgetting the oldest beyond [`PROFILE_CACHE_ENTRIES`] and
    /// every one read against another matrix: no reader asks for it again,
    /// and it would keep that whole matrix in memory.
    pub async fn put(&self, profile: Arc<KeptProfile>) {
        let mut kept = self.kept.lock().await;
        kept.retain(|earlier| {
            Arc::ptr_eq(&earlier.matrix, &profile.matrix)
                && (earlier.subject != profile.subject || earlier.weighing != profile.weighing)
        });
        while kept.len() >= PROFILE_CACHE_ENTRIES {
            kept.pop_front();
        }
        kept.push_back(profile);
    }
}
