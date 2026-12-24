//! What [`crate::TagReader`] reports for one file, and the limits a record
//! from an untrusted worker is checked against.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{
    ByteSpan, MAX_CHAPTERS, MAX_CHAPTER_TITLE_BYTES, MAX_ENTRIES, MAX_KEY_BYTES, MAX_VALUE_BYTES,
    REGION_HASH_VERSION,
};

/// Longest running time a record may claim: 10,000 hours, in milliseconds.
///
/// Far beyond any real audiobook; a larger value means a corrupt header.
pub const MAX_DURATION_MS: u64 = 10_000 * 3_600 * 1_000;

/// Most channels a record may claim: above any layout an audiobook or a
/// surround mix uses, so a larger value means a corrupt header.
pub const MAX_CHANNELS: u8 = 32;

/// Highest sample rate a record may claim, in hertz (768 kHz, the top of
/// any PCM or FLAC stream).
pub const MAX_SAMPLE_RATE_HZ: u32 = 768_000;

/// Most audio streams a record lists. A file with more is not an
/// audiobook any player could choose from; the rest are dropped and the
/// record marked truncated.
pub const MAX_STREAMS: usize = 32;

/// Longest stream name a record carries, in bytes.
pub const MAX_STREAM_NAME_BYTES: usize = 256;

/// Longest language tag a record carries, in bytes: the length RFC 5646
/// asks every implementation to support.
pub const MAX_LANGUAGE_BYTES: usize = 35;

/// Highest bitrate a stream may claim, in kilobits per second: above any
/// audiobook encoding, lossless included, so a larger value means a
/// corrupt header.
pub const MAX_STREAM_BITRATE_KBPS: u32 = 20_000;

/// The metadata one file carries in its own container.
///
/// Values are reported as the file holds them, without normalisation: the
/// resolver decides what they mean. Entries keep the file's order, and a
/// field may appear more than once (several artists, several genres).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagRecord {
    /// The container the file was read as.
    pub container: Container,
    /// Text values, in file order; at most [`MAX_ENTRIES`].
    pub entries: Vec<TagEntry>,
    /// Chapters, by start time; at most [`MAX_CHAPTERS`].
    pub chapters: Vec<Chapter>,
    /// Where [`Self::chapters`] came from; `None` exactly when there are none.
    pub chapter_source: Option<ChapterSource>,
    /// The running time, when the container states or implies one.
    pub duration: Option<Duration>,
    /// The audio streams, in container order; at most [`MAX_STREAMS`].
    /// MP3 and FLAC files hold exactly one; an MP4, Matroska or WebM file
    /// with no audio track (a video) holds none. When there are any,
    /// exactly one is the default ([`AudioStream::is_default`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<AudioStream>,
    /// The embedded cover picture, when there is one.
    pub cover: Option<EmbeddedCover>,
    /// Digest of the bytes that hold the metadata.
    pub region: RegionDigest,
    /// True when entries, chapters or values were cut to fit the limits, so
    /// the record is not everything the file holds.
    pub truncated: bool,
}

/// One audio stream of a file, as its container describes it.
///
/// A file with several streams carries alternatives a player chooses
/// between: other languages, other narrations, other qualities, or an
/// extra such as commentary. Values are as the container states them;
/// nothing is decoded to find them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioStream {
    /// The container's own id for the stream (an MP4 track id, an Ogg
    /// serial number; 0 for a container with one stream), so a remux and
    /// a later read name the same stream.
    pub track_ref: u64,
    /// The language as the file spells it (`eng`, `en-US`); `None` when
    /// the file says none or "undetermined". At most
    /// [`MAX_LANGUAGE_BYTES`] of ASCII letters, digits and `-`. The
    /// library normalises it before comparing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The stream's own title, when the container names it; at most
    /// [`MAX_STREAM_NAME_BYTES`] bytes, never empty and never containing
    /// NUL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the stream is for.
    pub role: StreamRole,
    /// True for the one stream a player should start with: the enabled
    /// MP4 track, the first enabled Matroska track flagged default, else
    /// the first.
    pub is_default: bool,
    /// The MP4 alternate group the stream belongs to: streams in one group
    /// are alternatives. `None` when the file states none (group 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_group: Option<u16>,
    /// How the stream is encoded, when the container names an encoding the
    /// reader knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<AudioCodec>,
    /// Channels, sample rate and AAC profile, as far as the stream's
    /// headers state them.
    #[serde(default, skip_serializing_if = "AudioFormat::is_unknown")]
    pub format: AudioFormat,
    /// The average bitrate the stream's headers state, in kilobits per
    /// second (an MP4 `esds` or `btrt` average); at most
    /// [`MAX_STREAM_BITRATE_KBPS`], never zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// The stream's own running time, when the container states it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<Duration>,
    /// The stream's own chapters, by start time, when the container gives
    /// it a chapter list of its own other than the one
    /// [`TagRecord::chapters`] came from (an MP4 audio track whose
    /// `tref/chap` names another text track). Empty otherwise: the stream
    /// plays the file-wide chapters, if any. Together with the file-wide
    /// list, at most [`MAX_CHAPTERS`] chapters in all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<Chapter>,
    /// True when the container names [`TagRecord::chapters`] as this
    /// stream's own list, in a file of several streams (an MP4 audio track
    /// whose `tref/chap` names the text track the file-wide list was read
    /// from). Only then is the file-wide list known to be this stream's
    /// timeline; such a stream has no [`Self::chapters`] of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plays_file_chapters: bool,
}

/// What an audio stream is for, as the container states it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamRole {
    /// A reading of the book; the role of every stream nothing else names.
    #[default]
    Main,
    /// A dubbed or translated reading (MPEG-DASH role `dub`).
    Dub,
    /// Commentary over or about the book, not a reading of it.
    Commentary,
    /// Audio description for listeners who cannot see the source.
    Description,
    /// A role the container names that is none of the above.
    Other,
}

impl StreamRole {
    /// The role's name as records and the database spell it (`main`,
    /// `dub`, ...), the same as its serialized form.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Dub => "dub",
            Self::Commentary => "commentary",
            Self::Description => "description",
            Self::Other => "other",
        }
    }

    /// The role [`Self::as_str`] spells `name`, or `None` for a name this
    /// build does not know.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Main,
            Self::Dub,
            Self::Commentary,
            Self::Description,
            Self::Other,
        ]
        .into_iter()
        .find(|role| role.as_str() == name)
    }

    /// True for a stream that reads the book (a main or dubbed reading),
    /// as opposed to an extra such as commentary.
    #[must_use]
    pub fn is_reading(self) -> bool {
        match self {
            Self::Main | Self::Dub => true,
            Self::Commentary | Self::Description | Self::Other => false,
        }
    }
}

/// True when `tag` is a language tag a record may carry: 1 to
/// [`MAX_LANGUAGE_BYTES`] ASCII letters, digits and hyphens, starting with
/// a letter.
#[must_use]
pub fn is_language_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_LANGUAGE_BYTES
        && tag.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The container formats the reader understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    /// ISO base media (`.m4b`, `.m4a`, `.mp4`): `ilst` items, Nero `chpl`
    /// and QuickTime chapter tracks.
    Mp4,
    /// MPEG audio (`.mp3`): an ID3v2 tag at the start, or failing that an
    /// ID3v1 tag at the end.
    Mp3,
    /// FLAC: Vorbis comments, pictures and `STREAMINFO`.
    Flac,
    /// Ogg (`.opus`, `.ogg`, `.oga`) holding Opus or Vorbis: the stream's
    /// comment header and the last page's granule position.
    Ogg,
    /// Matroska (`.mka`, `.mkv`): the segment's tracks, chapters, tags and
    /// attached cover.
    Matroska,
    /// WebM (`.webm`), the Matroska subset browsers play: read as
    /// Matroska.
    Webm,
}

/// The audio encodings the reader tells apart.
///
/// The encoding decides whether a file is a lossless copy of its source,
/// which is what lets a library keep the better of two copies of one
/// edition (library data model ADR, section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    /// MPEG-4 AAC (`mp4a` sample entry), lossy.
    Aac,
    /// Apple Lossless (`alac` sample entry).
    Alac,
    /// FLAC, in its own container or in MP4 (`fLaC` sample entry).
    Flac,
    /// MPEG audio layer I, II or III, lossy.
    Mp3,
    /// Opus, in Ogg or in MP4 (`Opus` sample entry), lossy.
    Opus,
    /// Vorbis, in Ogg, lossy.
    Vorbis,
    /// Dolby Digital Plus (`ec-3` sample entry), lossy.
    Eac3,
    /// Dolby AC-4 (`ac-4` sample entry), lossy.
    Ac4,
}

impl AudioCodec {
    /// The codec's name as records and the web API spell it (`aac`,
    /// `opus`, `eac3`, ...), the same as its serialized form.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Alac => "alac",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Vorbis => "vorbis",
            Self::Eac3 => "eac3",
            Self::Ac4 => "ac4",
        }
    }

    /// The codec [`Self::as_str`] spells `name`, or `None` for a name this
    /// build does not know.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Aac,
            Self::Alac,
            Self::Flac,
            Self::Mp3,
            Self::Opus,
            Self::Vorbis,
            Self::Eac3,
            Self::Ac4,
        ]
        .into_iter()
        .find(|codec| codec.as_str() == name)
    }

    /// True when decoding gives back the source audio bit for bit.
    #[must_use]
    pub fn is_lossless(self) -> bool {
        match self {
            Self::Alac | Self::Flac => true,
            Self::Aac | Self::Mp3 | Self::Opus | Self::Vorbis | Self::Eac3 | Self::Ac4 => false,
        }
    }

    /// The codec an MP4 audio sample entry of type `format` holds, when the
    /// reader knows it.
    #[must_use]
    pub fn from_sample_entry(format: [u8; 4]) -> Option<Self> {
        match &format {
            b"mp4a" => Some(Self::Aac),
            b"alac" => Some(Self::Alac),
            b"fLaC" => Some(Self::Flac),
            b".mp3" => Some(Self::Mp3),
            b"Opus" => Some(Self::Opus),
            b"ec-3" => Some(Self::Eac3),
            b"ac-4" => Some(Self::Ac4),
            _ => None,
        }
    }
}

/// What a stream's headers state about its audio, besides the codec.
///
/// Each value is `None` when the headers do not state it. Nothing is
/// decoded to find these, so an AAC stream that signals HE-AAC only
/// implicitly (in its first frames) reads as [`AacProfile::Lc`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioFormat {
    /// Output channels: 1 for mono, 2 for stereo; at most [`MAX_CHANNELS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u8>,
    /// Output sample rate in hertz (for HE-AAC, the rate after spectral
    /// band replication; for Opus, the encoder's input rate when the stream
    /// states it); at most [`MAX_SAMPLE_RATE_HZ`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate_hz: Option<u32>,
    /// The AAC profile, for an AAC stream whose decoder configuration names
    /// one the reader knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aac_profile: Option<AacProfile>,
}

impl AudioFormat {
    /// True when the headers stated none of the values.
    #[must_use]
    pub fn is_unknown(&self) -> bool {
        *self == Self::default()
    }
}

/// The AAC profiles a library tells apart, from the audio object type of
/// an MPEG-4 `AudioSpecificConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AacProfile {
    /// AAC Low Complexity (object type 2), what most stores sell.
    Lc,
    /// HE-AAC: AAC with spectral band replication (object type 5).
    He,
    /// HE-AAC v2: HE-AAC with parametric stereo (object type 29).
    HeV2,
    /// Extended HE-AAC, the USAC codec (object type 42).
    Xhe,
}

impl AacProfile {
    /// The profile's name as records and the web API spell it (`lc`, `he`,
    /// `he_v2`, `xhe`), the same as its serialized form.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lc => "lc",
            Self::He => "he",
            Self::HeV2 => "he_v2",
            Self::Xhe => "xhe",
        }
    }

    /// The profile [`Self::as_str`] spells `name`, or `None` for a name
    /// this build does not know.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Lc, Self::He, Self::HeV2, Self::Xhe]
            .into_iter()
            .find(|profile| profile.as_str() == name)
    }

    /// The profile of MPEG-4 audio object type `object_type`, when it is
    /// one of the four.
    #[must_use]
    pub fn from_object_type(object_type: u8) -> Option<Self> {
        match object_type {
            2 => Some(Self::Lc),
            5 => Some(Self::He),
            29 => Some(Self::HeV2),
            42 => Some(Self::Xhe),
            _ => None,
        }
    }
}

impl Container {
    /// The media type files of this container are stored and served as.
    #[must_use]
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Mp4 => "audio/mp4",
            Self::Mp3 => "audio/mpeg",
            Self::Flac => "audio/flac",
            Self::Ogg => "audio/ogg",
            Self::Matroska => "audio/x-matroska",
            Self::Webm => "audio/webm",
        }
    }
}

/// One text value from the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagEntry {
    /// Which field the value belongs to.
    pub field: TagField,
    /// The value; at most [`MAX_VALUE_BYTES`] bytes, never containing NUL.
    pub value: String,
}

/// The field a [`TagEntry`] fills.
///
/// The named variants are the fields every supported container has a
/// standard slot for. Everything else keeps the container's own key, so no
/// value is dropped for want of a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TagField {
    /// Track or book title (`©nam`, `TIT2`, `TITLE`).
    Title,
    /// Subtitle (`TIT3`, `SUBTITLE`).
    Subtitle,
    /// Album, which audiobook tools use for the book title (`©alb`, `TALB`, `ALBUM`).
    Album,
    /// Artist, usually the author (`©ART`, `TPE1`, `ARTIST`).
    Artist,
    /// Album artist (`aART`, `TPE2`, `ALBUMARTIST`).
    AlbumArtist,
    /// Composer, which audiobook tools use for the narrator (`©wrt`, `TCOM`, `COMPOSER`).
    Composer,
    /// Genre (`©gen`, `TCON`, `GENRE`).
    Genre,
    /// Release date or year, as written (`©day`, `TDRC`/`TYER`, `DATE`).
    Date,
    /// Comment (`©cmt`, `COMM`, `COMMENT`).
    Comment,
    /// Short description (`desc`, `DESCRIPTION`).
    Description,
    /// Long description (`ldes`).
    LongDescription,
    /// Publisher (`©pub`, `TPUB`, `PUBLISHER`, `ORGANIZATION`).
    Publisher,
    /// Copyright (`cprt`, `TCOP`, `COPYRIGHT`).
    Copyright,
    /// Language (`TLAN`, `LANGUAGE`).
    Language,
    /// Track number, as `n` or `n/total` (`trkn`, `TRCK`, `TRACKNUMBER`).
    Track,
    /// Disc number, as `n` or `n/total` (`disk`, `TPOS`, `DISCNUMBER`).
    Disc,
    /// Grouping (`©grp`, `GRP1`/`TIT1`, `GROUPING`).
    Grouping,
    /// A user-defined value: an MP4 `----` item, an ID3 `TXXX` frame, or a
    /// Vorbis comment key with no named field.
    Freeform {
        /// The MP4 `mean` (such as `com.apple.iTunes` or
        /// `com.pilabor.tone`); `None` for ID3 and Vorbis.
        namespace: Option<String>,
        /// The item name, `TXXX` description or comment key.
        name: String,
    },
    /// A standard container field with no named variant, by its native key
    /// (an MP4 atom such as `©too`, an ID3 frame id such as `TENC`).
    Native {
        /// The atom or frame id.
        id: String,
    },
}

impl TagField {
    /// The keys this field carries, for the length checks.
    fn keys(&self) -> impl Iterator<Item = &str> {
        let (first, second) = match self {
            Self::Freeform { namespace, name } => (namespace.as_deref(), Some(name.as_str())),
            Self::Native { id } => (Some(id.as_str()), None),
            Self::Title
            | Self::Subtitle
            | Self::Album
            | Self::Artist
            | Self::AlbumArtist
            | Self::Composer
            | Self::Genre
            | Self::Date
            | Self::Comment
            | Self::Description
            | Self::LongDescription
            | Self::Publisher
            | Self::Copyright
            | Self::Language
            | Self::Track
            | Self::Disc
            | Self::Grouping => (None, None),
        };
        first.into_iter().chain(second)
    }
}

/// One chapter mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chapter {
    /// Start, in milliseconds from the beginning of the file.
    pub start_ms: u64,
    /// Title; at most [`MAX_CHAPTER_TITLE_BYTES`] bytes, never containing NUL.
    pub title: String,
}

/// Which structure a file's chapters were read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterSource {
    /// A QuickTime chapter text track (what Apple players and Bookclerk use).
    Mp4Track,
    /// A Nero `chpl` box, read when there is no chapter track.
    Mp4Nero,
    /// ID3v2 `CHAP` frames.
    Id3Chap,
    /// Vorbis `CHAPTERnnn` / `CHAPTERnnnNAME` comments.
    VorbisComment,
    /// Matroska `Chapters`: the default ordinary edition.
    Matroska,
}

/// A running time and how it was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Duration {
    /// Milliseconds; at most [`MAX_DURATION_MS`].
    pub ms: u64,
    /// Whether the container states it or it was estimated.
    pub precision: DurationPrecision,
}

/// How a [`Duration`] was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurationPrecision {
    /// Stated by the container (MP4 `mvhd`, FLAC `STREAMINFO`, an MP3
    /// Xing/Info/VBRI frame count), or every MP3 frame was counted.
    Exact,
    /// Worked out from the MP3 frames in the first 64 KiB and the audio
    /// size: right for constant bit rate files, close for variable ones.
    Estimated,
}

/// Where the embedded cover is and what it is, without its bytes.
///
/// The host fetches [`Self::span`] itself and hands it to the cover worker,
/// so a page of tag replies never carries pictures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddedCover {
    /// The picture format, sniffed from its first bytes (not the declared
    /// MIME type).
    pub format: PictureFormat,
    /// Picture size in bytes.
    pub len: u64,
    /// SHA-256 of the picture bytes.
    pub sha256: Sha256Digest,
    /// Where the picture bytes lie in the file, when they are stored as is
    /// (not inside an unsynchronised ID3 tag).
    pub span: Option<ByteSpan>,
}

/// The format of an embedded picture, from its signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureFormat {
    /// JPEG (`FF D8 FF`).
    Jpeg,
    /// PNG.
    Png,
    /// WebP (`RIFF....WEBP`).
    Webp,
    /// GIF.
    Gif,
    /// BMP (`BM`).
    Bmp,
    /// None of the above.
    Unknown,
}

impl PictureFormat {
    /// The format whose signature `bytes` starts with.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Self {
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Self::Jpeg
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Self::Png
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Self::Webp
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Self::Gif
        } else if bytes.starts_with(b"BM") {
            Self::Bmp
        } else {
            Self::Unknown
        }
    }
}

/// Digest of a file's metadata region.
///
/// The region is the bytes that hold tags and chapters and nothing else: an
/// MP4's `udta` and `meta` boxes, its chapter track tables and the chapter
/// title samples; an MP3's ID3v2 and ID3v1 tags; a FLAC's Vorbis comment,
/// picture and cue sheet blocks. Re-encoding the audio or moving it leaves
/// the digest alone unless the tags move with it; editing a tag changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionDigest {
    /// How the digest was computed; [`REGION_HASH_VERSION`] today. A later
    /// version means stored digests are recomputed, not compared.
    pub version: u16,
    /// SHA-256 over each region span in file order, each as its length (a
    /// big-endian `u64`) followed by its bytes.
    pub sha256: Sha256Digest,
    /// Total bytes the digest covers.
    pub len: u64,
}

/// A SHA-256 digest, written as 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sha256Digest(pub [u8; 32]);

impl fmt::Debug for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sha256Digest({})", hex::encode(self.0))
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl Serialize for Sha256Digest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(self.0))
    }
}

impl<'de> Deserialize<'de> for Sha256Digest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.len() != 64 || text.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(serde::de::Error::custom(
                "digest must be 64 lowercase hex digits",
            ));
        }
        let mut bytes = [0u8; 32];
        hex::decode_to_slice(&text, &mut bytes).map_err(serde::de::Error::custom)?;
        Ok(Self(bytes))
    }
}

/// Why a [`TagRecord`] from the worker was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    /// More entries or chapters than the limits allow.
    #[error("record has too many {0}")]
    TooMany(&'static str),
    /// A key, value or title is empty where it may not be, too long, or
    /// contains NUL.
    #[error("record has a bad {0}")]
    BadText(&'static str),
    /// Chapters are not in start order.
    #[error("chapters are out of order")]
    ChapterOrder,
    /// `chapter_source` does not agree with whether there are chapters.
    #[error("chapter source does not match the chapters")]
    ChapterSource,
    /// A duration over [`MAX_DURATION_MS`].
    #[error("duration is out of range")]
    Duration,
    /// A codec the container cannot hold (an MP3 or FLAC file always holds
    /// its own).
    #[error("codec does not match the container")]
    Codec,
    /// Channels or a sample rate of zero or over the limits, or an AAC
    /// profile on audio that is not AAC.
    #[error("audio format is out of range")]
    Format,
    /// A cover span outside the file or of the wrong length.
    #[error("cover span is outside the file")]
    CoverSpan,
    /// A region digest that covers more bytes than the file has.
    #[error("region digest covers more than the file")]
    RegionLen,
    /// A region digest of another version.
    #[error("region digest version {0} is not {REGION_HASH_VERSION}")]
    RegionVersion(u16),
    /// A stream list a reader cannot produce: two streams with one id, no
    /// default or several, a bad language tag, or the wrong count for the
    /// container.
    #[error("record has a bad stream list: {0}")]
    Streams(&'static str),
}

/// Checks `text` against a byte limit and the NUL rule.
fn check_text(
    text: &str,
    max: usize,
    empty_ok: bool,
    what: &'static str,
) -> Result<(), RecordError> {
    if text.len() > max || text.contains('\0') || (!empty_ok && text.is_empty()) {
        return Err(RecordError::BadText(what));
    }
    Ok(())
}

impl TagRecord {
    /// The stream a player starts with ([`AudioStream::is_default`]), or
    /// `None` for a file with no audio stream.
    #[must_use]
    pub fn default_stream(&self) -> Option<&AudioStream> {
        self.streams.iter().find(|stream| stream.is_default)
    }

    /// Whether the file holds audio at all: false for an MP4, Matroska or
    /// WebM file whose tracks are all video, text or pictures.
    #[must_use]
    pub fn has_audio(&self) -> bool {
        !self.streams.is_empty()
    }

    /// The default stream's encoding, when the reader knows it.
    #[must_use]
    pub fn codec(&self) -> Option<AudioCodec> {
        self.default_stream().and_then(|stream| stream.codec)
    }

    /// The default stream's channels, sample rate and AAC profile; all
    /// unknown when there is no stream.
    #[must_use]
    pub fn format(&self) -> AudioFormat {
        self.default_stream()
            .map(|stream| stream.format)
            .unwrap_or_default()
    }

    /// Checks the stream list against the reader's rules (see
    /// [`Self::validate`]).
    fn validate_streams(&self) -> Result<(), RecordError> {
        if self.streams.len() > MAX_STREAMS {
            return Err(RecordError::TooMany("streams"));
        }
        let defaults = self.streams.iter().filter(|s| s.is_default).count();
        if !self.streams.is_empty() && defaults != 1 {
            return Err(RecordError::Streams("there must be exactly one default"));
        }
        let mut refs: Vec<u64> = self.streams.iter().map(|s| s.track_ref).collect();
        refs.sort_unstable();
        if refs.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(RecordError::Streams("two streams share an id"));
        }
        // Ids are MP4 track ids, Ogg serials and Matroska track numbers,
        // all 32 bits here; the one stream of an MP3 or FLAC is 0.
        let ids_fit = self.streams.iter().all(|s| match self.container {
            Container::Mp3 | Container::Flac => s.track_ref == 0,
            Container::Mp4 | Container::Ogg | Container::Matroska | Container::Webm => {
                u32::try_from(s.track_ref).is_ok()
            }
        });
        if !ids_fit {
            return Err(RecordError::Streams("a stream id is out of range"));
        }
        let count_fits = match self.container {
            Container::Mp3 | Container::Flac => self.streams.len() == 1,
            Container::Ogg => !self.streams.is_empty(),
            Container::Mp4 | Container::Matroska | Container::Webm => true,
        };
        if !count_fits {
            return Err(RecordError::Streams("wrong stream count for the container"));
        }
        for stream in &self.streams {
            let codec_fits = match (self.container, stream.codec) {
                (Container::Mp3, Some(AudioCodec::Mp3))
                | (Container::Flac, Some(AudioCodec::Flac))
                | (Container::Ogg, Some(AudioCodec::Opus | AudioCodec::Vorbis))
                | (Container::Mp4 | Container::Matroska | Container::Webm, _) => true,
                (Container::Mp3 | Container::Flac | Container::Ogg, _) => false,
            };
            if !codec_fits {
                return Err(RecordError::Codec);
            }
            let format = stream.format;
            if format
                .channels
                .is_some_and(|channels| channels == 0 || channels > MAX_CHANNELS)
                || format
                    .sample_rate_hz
                    .is_some_and(|rate| rate == 0 || rate > MAX_SAMPLE_RATE_HZ)
                || (format.aac_profile.is_some() && stream.codec != Some(AudioCodec::Aac))
            {
                return Err(RecordError::Format);
            }
            if stream
                .language
                .as_deref()
                .is_some_and(|tag| !is_language_tag(tag))
            {
                return Err(RecordError::Streams("bad language tag"));
            }
            if let Some(name) = &stream.name {
                check_text(name, MAX_STREAM_NAME_BYTES, false, "stream name")?;
            }
            if stream.plays_file_chapters
                && (self.chapters.is_empty() || !stream.chapters.is_empty())
            {
                return Err(RecordError::Streams(
                    "a stream plays file chapters there are none of, or has its own",
                ));
            }
            if stream
                .bitrate_kbps
                .is_some_and(|kbps| kbps == 0 || kbps > MAX_STREAM_BITRATE_KBPS)
                || stream.alt_group == Some(0)
            {
                return Err(RecordError::Format);
            }
            if stream.duration.is_some_and(|d| d.ms > MAX_DURATION_MS) {
                return Err(RecordError::Duration);
            }
        }
        Ok(())
    }

    /// Checks a record that came from the worker against the reader's
    /// limits, so a compromised worker cannot hand the host more than an
    /// honest reader would.
    ///
    /// # Arguments
    ///
    /// * `file_size` - Size of the file the record describes, in bytes.
    ///
    /// # Errors
    ///
    /// The first [`RecordError`] found.
    pub fn validate(&self, file_size: u64) -> Result<(), RecordError> {
        if self.entries.len() > MAX_ENTRIES {
            return Err(RecordError::TooMany("entries"));
        }
        for entry in &self.entries {
            check_text(&entry.value, MAX_VALUE_BYTES, true, "value")?;
            for key in entry.field.keys() {
                check_text(key, MAX_KEY_BYTES, false, "key")?;
            }
        }
        let lists = std::iter::once(&self.chapters)
            .chain(self.streams.iter().map(|stream| &stream.chapters));
        let total = lists.clone().map(Vec::len).fold(0, usize::saturating_add);
        if total > MAX_CHAPTERS {
            return Err(RecordError::TooMany("chapters"));
        }
        for list in lists {
            for chapter in list {
                check_text(
                    &chapter.title,
                    MAX_CHAPTER_TITLE_BYTES,
                    true,
                    "chapter title",
                )?;
            }
            if list
                .windows(2)
                .any(|pair| pair[0].start_ms > pair[1].start_ms)
            {
                return Err(RecordError::ChapterOrder);
            }
            if list
                .iter()
                .any(|chapter| chapter.start_ms > MAX_DURATION_MS)
            {
                return Err(RecordError::Duration);
            }
        }
        if self.chapters.is_empty() != self.chapter_source.is_none() {
            return Err(RecordError::ChapterSource);
        }
        if self.duration.is_some_and(|d| d.ms > MAX_DURATION_MS) {
            return Err(RecordError::Duration);
        }
        if let Some(cover) = &self.cover {
            if let Some(span) = cover.span {
                if span.len != cover.len || span.end().is_none_or(|end| end > file_size) {
                    return Err(RecordError::CoverSpan);
                }
            }
            if cover.len > file_size {
                return Err(RecordError::CoverSpan);
            }
        }
        self.validate_streams()?;
        if self.region.version != REGION_HASH_VERSION {
            return Err(RecordError::RegionVersion(self.region.version));
        }
        if self.region.len > file_size {
            return Err(RecordError::RegionLen);
        }
        Ok(())
    }
}
