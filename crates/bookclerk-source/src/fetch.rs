//! Host-side fetch options: packaging knobs plus scratch-cache limits.
//!
//! [`FetchOptions`] carries [`DownloadOptions`], which is built from the
//! host configuration, so it stays in this crate rather than in the slim
//! `bookclerk-storefront` crate guests link.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::options::DownloadOptions;

/// Name of the manifest the host keeps in a resume folder (and the prefix of
/// its staged copy). It is small bounded metadata (one entry per fetched
/// file), so neither the drain's budget nor the acquire's scratch quota
/// counts it: both measure the same bytes, the files' own.
pub const RESUME_MANIFEST: &str = ".resume.json";

/// Why a [`ScratchBudget`] gave a fetch no more room.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScratchDenied {
    /// The fetch would pass the scratch quota it shares with everything else
    /// that holds scratch now.
    #[error("acquire scratch quota exceeded ({needed} > {limit} bytes)")]
    Full {
        /// Most bytes this fetch may hold beside what others hold.
        limit: u64,
        /// Bytes it asked to hold.
        needed: u64,
    },
    /// The shared reservation could not be read or written.
    #[error("the acquire scratch quota could not be checked: {0}")]
    Unknown(String),
}

/// The scratch one fetch may fill, taken from a quota that every acquire of
/// the install shares.
///
/// Room is reserved before bytes land, so fetches that run at the same time
/// never pass the quota together. A fetch asks for the total it is about to
/// hold ([`Self::cover`]); an implementation may reserve a little ahead, so
/// most calls cost nothing.
#[async_trait::async_trait]
pub trait ScratchBudget: Send + Sync + std::fmt::Debug {
    /// Makes sure the fetch may hold `bytes` in total.
    ///
    /// # Errors
    ///
    /// [`ScratchDenied`] when that does not fit beside what others hold, or
    /// the quota cannot be checked; what was reserved before stays.
    async fn cover(&self, bytes: u64) -> std::result::Result<(), ScratchDenied>;

    /// Reserves `bytes` in total, or as much of them as fits, for a step
    /// whose output size is only guessed before it runs (an archive
    /// expansion). Unlike [`Self::cover`] it never reserves ahead, so what
    /// is not asked for stays free for others.
    ///
    /// # Returns
    ///
    /// Bytes the fetch may now hold in total: less than `bytes` when no
    /// more fits, and more when it had more already.
    ///
    /// # Errors
    ///
    /// [`ScratchDenied`] when the quota cannot be checked.
    async fn cover_up_to(&self, bytes: u64) -> std::result::Result<u64, ScratchDenied>;
}

/// A budget of a fixed number of bytes that nothing else shares.
#[derive(Debug, Clone, Copy)]
pub struct FixedScratch(pub u64);

#[async_trait::async_trait]
impl ScratchBudget for FixedScratch {
    async fn cover(&self, bytes: u64) -> std::result::Result<(), ScratchDenied> {
        if bytes > self.0 {
            return Err(ScratchDenied::Full {
                limit: self.0,
                needed: bytes,
            });
        }
        Ok(())
    }

    async fn cover_up_to(&self, _bytes: u64) -> std::result::Result<u64, ScratchDenied> {
        Ok(self.0)
    }
}

/// Options passed to [`crate::ContentSource::fetch_title`].
#[derive(Debug, Clone)]
pub struct FetchOptions {
    /// Packaging / naming knobs for this acquire (from `[output]` + destination).
    pub download: DownloadOptions,
    /// Absolute directory for scratch downloads for this fetch.
    pub cache_dir: PathBuf,
    /// Root files directory (`BOOKCLERK_FILES_DIR`). Used for CDM / Widevine path
    /// resolution by Audible. Non-auth operations only; auth is loaded from the
    /// [`bookclerk_library::LibraryStore`] passed directly to the trait method.
    pub files_dir: PathBuf,
    /// What bounds the bytes the fetch holds in scratch, when bounded: the
    /// drained files, and while the guest's call runs, what it downloads
    /// into its own scratch first.
    pub budget: Option<Arc<dyn ScratchBudget>>,
    /// Cooperative cancel for mid-fetch quota or a lost job fence.
    pub cancel: Option<Arc<AtomicBool>>,
    /// Folder kept between attempts at this title where the host drains the
    /// files a guest streams back, so a retry resumes each file at the bytes
    /// already held. [`Self::budget`] covers what it holds plus what the
    /// fetch adds. `None` drains into a fresh folder under `cache_dir` with
    /// nothing to resume. The acquire removes it once the title is stored.
    pub resume_dir: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_fixed_budget_refuses_the_first_byte_past_it() {
        let budget = FixedScratch(16);
        assert_eq!(budget.cover(16).await, Ok(()));
        assert_eq!(
            budget.cover(17).await,
            Err(ScratchDenied::Full {
                limit: 16,
                needed: 17
            })
        );
        assert_eq!(budget.cover_up_to(1).await, Ok(16));
    }
}
