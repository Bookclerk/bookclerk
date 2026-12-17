//! A recording's track: its expression kind, abridgement and language.
//!
//! The data type behind queue entries and wishes ([`crate::models`]); the
//! library's `store::recording_tracks` groups and reads tracks from the
//! store.

use bookclerk_resolve::{Abridgement, ExpressionKind};
use serde::{Deserialize, Serialize};

/// How a recording realises its work, as a track names it
/// (`expressions.kind`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RecordingKind {
    /// A reading of the text by one or more narrators.
    Narration,
    /// A full-cast dramatisation or performance.
    Dramatisation,
    /// Audio that is itself the first realisation (a podcast episode, an
    /// original single-voice production).
    OriginalAudio,
    /// The written text, as sold in print and ebook editions.
    Text,
    /// Sequential art: comics, graphic novels, manga.
    Graphic,
}

impl From<ExpressionKind> for RecordingKind {
    fn from(kind: ExpressionKind) -> Self {
        match kind {
            ExpressionKind::Narration => Self::Narration,
            ExpressionKind::Dramatisation => Self::Dramatisation,
            ExpressionKind::OriginalAudio => Self::OriginalAudio,
            ExpressionKind::Text => Self::Text,
            ExpressionKind::Graphic => Self::Graphic,
        }
    }
}

impl RecordingKind {
    /// The stored spelling of this kind (`expressions.kind`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Narration => ExpressionKind::Narration.as_str(),
            Self::Dramatisation => ExpressionKind::Dramatisation.as_str(),
            Self::OriginalAudio => ExpressionKind::OriginalAudio.as_str(),
            Self::Text => ExpressionKind::Text.as_str(),
            Self::Graphic => ExpressionKind::Graphic.as_str(),
        }
    }
}

/// One kind of recording of a work: its expression's kind, whether it is
/// abridged and its language.
///
/// An expression whose abridgement the store did not say counts as
/// unabridged, so a missing value never splits a series into two tracks.
/// A track with no language matches a track of any language
/// ([`RecordingTrack::accepts`]).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, utoipa::ToSchema,
)]
pub struct RecordingTrack {
    /// How the recording realises the work.
    pub kind: RecordingKind,
    /// True for an abridged recording.
    #[schema(example = false)]
    pub abridged: bool,
    /// The recording's language, in the resolver's one spelling per
    /// language (`en`); absent when no store said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "en")]
    pub language: Option<String>,
}

impl RecordingTrack {
    /// The track of a stored expression row.
    ///
    /// # Arguments
    ///
    /// * `kind` - `expressions.kind`.
    /// * `abridgement` - `expressions.abridgement`.
    /// * `language` - `expressions.language`; blank, or the `*` a
    ///   [`key`](Self::key) spells no language with, counts as unknown, so
    ///   two different tracks never share a key.
    ///
    /// # Returns
    ///
    /// `None` when `kind` names no expression kind (a row written by a
    /// newer version).
    #[must_use]
    pub fn of_expression(kind: &str, abridgement: &str, language: Option<&str>) -> Option<Self> {
        let kind = ExpressionKind::parse(kind)?;
        Some(Self {
            kind: kind.into(),
            abridged: Abridgement::parse(abridgement) == Some(Abridgement::Abridged),
            language: language
                .map(str::trim)
                .filter(|l| !l.is_empty() && *l != "*")
                .map(str::to_string),
        })
    }

    /// The key that names this track in a URL or a queue entry:
    /// `kind:full|abridged:language`, with `*` for no language
    /// (`narration:full:en`). Keys are compared, never parsed.
    #[must_use]
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.kind.as_str(),
            if self.abridged { "abridged" } else { "full" },
            self.language.as_deref().unwrap_or("*"),
        )
    }

    /// True when a holding of `held` satisfies a wish for this track: the
    /// same kind and abridgement, and the same language where both say one.
    #[must_use]
    pub fn accepts(&self, held: &Self) -> bool {
        self.kind == held.kind
            && self.abridged == held.abridged
            && match (&self.language, &held.language) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}
