//! SeaORM entity for `edition_file_streams`: each audio stream a probe
//! found in one stored file (`edition_files`), so a file that carries
//! several languages or qualities keeps all of them
//! (`docs/adr/audio-streams.md`). Written with the file's probe, in one
//! batch, by `crate::LibraryStore::set_edition_file_probe` and its
//! siblings; read back with the file only when [`Model::probed_at`]
//! matches the file row's.

use sea_orm::entity::prelude::*;

/// Row shape for one audio stream of one stored file.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_file_streams")]
pub struct Model {
    /// Output destination id of the file (`local`, `s3`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub destination: String,
    /// Storage key of the file on that destination.
    #[sea_orm(primary_key, auto_increment = false)]
    pub storage_key: String,
    /// Position of the stream among the file's audio streams, from 0, in
    /// container order; below 32.
    #[sea_orm(primary_key, auto_increment = false)]
    pub stream_index: i64,
    /// The `edition_files.probed_at` of the probe that wrote the row; the
    /// row describes the file only while the two match.
    pub probed_at: String,
    /// The container's own id for the stream (an MP4 track id, an Ogg
    /// serial; 0 for a container with one stream).
    pub track_ref: i64,
    /// Normalized primary language code (`en`, `es`); `None` when the
    /// file does not say.
    pub language: Option<String>,
    /// The stream's own title, when the container names one.
    pub name: Option<String>,
    /// What the stream is to a listener (`main`, `dub`, `commentary`,
    /// `description`, `other`).
    pub role: String,
    /// 1 for the one stream a player without a track picker plays; 0
    /// otherwise (an integer, as every flag column is).
    pub is_default: i64,
    /// MP4 alternate group: streams in one group are alternatives; `None`
    /// when the file states none.
    pub alt_group: Option<i64>,
    /// The audio encoding (`aac`, `mp3`, `opus`, ...), when the tag reader
    /// knows it.
    pub codec: Option<String>,
    /// The AAC profile (`lc`, `he`, `he_v2`, `xhe`) of an AAC stream whose
    /// decoder configuration names one.
    pub aac_profile: Option<String>,
    /// Output channels, when the headers state them.
    pub channels: Option<i64>,
    /// Output sample rate in hertz, when the headers state it.
    pub sample_rate_hz: Option<i64>,
    /// The stream's own average bitrate in kilobits per second, when the
    /// container states it.
    pub bitrate_kbps: Option<i64>,
    /// The running time a player sees, in milliseconds; null when unknown,
    /// never zero.
    pub duration_ms: Option<i64>,
    /// The expression (`expressions.id`) the stream reads: the edition's
    /// own for a stream in its language or in none, the work's expression
    /// in the stream's language otherwise; `None` for a commentary or a
    /// description, and until the stream is linked.
    pub expression_id: Option<String>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
