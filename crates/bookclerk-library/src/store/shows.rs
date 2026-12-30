//! Followed shows: the podcasts people of the library follow, what each
//! follower wants of them, and the episodes they list
//! (`docs/adr/followed-shows.md`).
//!
//! A show is one row however many people follow it, so the library reads it
//! once for everybody. Its address is sealed like a password. Its episodes
//! are kept as light rows; one becomes a work of the library only when it is
//! downloaded.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::keyset::{read_keyset, read_keyset_limit, KeyOrder};
use super::library_model::{find_chunked, find_chunked_paged};
use super::write_batches::WriteBatches;
use super::{DiscoverSubject, LibraryStore};
use crate::column_read::SelectColumnExt as _;
use crate::entities::{followed_shows, holdings, show_episodes, show_follows};
use crate::error::{LibraryError, Result};
use crate::secrets::{
    build_sealed_record, get_secret, secret_account_type, secret_kind, unseal_secret, upsert_secret,
};
use crate::store_support::{batch, live};
use bookclerk_library_schema::live::LiveTopic;

/// Most shows one person follows; one past it is refused.
pub const MAX_FOLLOWED_SHOWS: usize = 1_000;

/// Longest stored record of an episode, in bytes of JSON.
pub const MAX_EPISODE_RECORD_BYTES: usize = 24 * 1024;

/// `encrypted_secrets.name` of a show's address.
const SHOW_ADDRESS_NAME: &str = "address";

/// Which new episodes of a show are downloaded for a follower.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeDownloads {
    /// None: the follower picks episodes themselves.
    None,
    /// The newest few when the follow starts, then each new one.
    New,
}

impl EpisodeDownloads {
    /// Every rule, in the order of the `downloads` CHECK list.
    pub const ALL: [Self; 2] = [Self::None, Self::New];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::New => "new",
        }
    }

    /// Parses the stored spelling; `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.as_str() == s)
    }
}

/// Why a show could not be read last time.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ShowProblem {
    /// The address answers with no show any more.
    NotFound,
    /// The show asks who is reading.
    SignIn,
    /// It has become one member's own, which is not kept in a library its
    /// other patrons can hear.
    Personal,
    /// Its site did not answer, or answered with something unreadable.
    Unavailable,
}

impl ShowProblem {
    /// Every problem, in the order of the `problem` CHECK list.
    pub const ALL: [Self; 4] = [
        Self::NotFound,
        Self::SignIn,
        Self::Personal,
        Self::Unavailable,
    ];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::SignIn => "sign_in",
            Self::Personal => "personal",
            Self::Unavailable => "unavailable",
        }
    }

    /// Parses the stored spelling; `None` for none and for an unknown one.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|problem| problem.as_str() == s)
    }
}

/// A show the library follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowedShow {
    /// Its id here.
    pub id: String,
    /// PluginKey of the store that lists it.
    pub plugin_key: String,
    /// The store's id for it.
    pub product_id: String,
    /// The store's alias (`podcasts`).
    pub source: String,
    /// Its name, as the store last gave it.
    pub title: String,
    /// The name of the site it is on; empty for a show the store knows by
    /// product id.
    pub site: String,
    /// Its own web page, when it names one.
    pub website: Option<String>,
    /// The store's word for what was read last; empty until every page was
    /// read once.
    pub token: String,
    /// When it is read again.
    pub next_check_at: DateTime<Utc>,
    /// When it was last read.
    pub checked_at: Option<DateTime<Utc>>,
    /// Readings that failed since one succeeded.
    pub failures: u32,
    /// Why the last reading failed.
    pub problem: Option<ShowProblem>,
    /// Whether it says it publishes nothing more.
    pub ended: bool,
}

/// A show to start following, as its first page described it.
#[derive(Clone)]
pub struct NewShow<'a> {
    /// PluginKey of the store that lists it.
    pub plugin_key: &'a str,
    /// The store's alias.
    pub source: &'a str,
    /// The store's id for it.
    pub product_id: &'a str,
    /// Its name.
    pub title: &'a str,
    /// The name of the site it is on, or empty.
    pub site: &'a str,
    /// Its address, for a store that finds shows by address. A secret.
    pub address: Option<&'a str>,
}

/// How a whole reading of a show ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowRead<'a> {
    /// Its name now; `None` when the reading said nothing changed.
    pub title: Option<&'a str>,
    /// Its own web page now, with [`Self::title`].
    pub website: Option<&'a str>,
    /// The store's word for what was read.
    pub token: &'a str,
    /// When to read it again.
    pub next_check_at: DateTime<Utc>,
    /// Whether it says it publishes nothing more.
    pub ended: bool,
}

/// One person following one show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowFollow {
    /// The follower's Discover subject key (`user:<id>`, …).
    pub subject_key: String,
    /// The follower's portal identity; `None` for the operator.
    pub identity_id: Option<i64>,
    /// The show's id here.
    pub show_id: String,
    /// Whether new episodes send the person a notification.
    pub notify: bool,
    /// Which new episodes are downloaded for them.
    pub downloads: EpisodeDownloads,
    /// When the follow was made.
    pub created_at: DateTime<Utc>,
}

/// What a person wants of a show; a field left out keeps its value, or its
/// default on a new follow (notify, and download new episodes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShowFollowChoice {
    /// Whether new episodes send a notification.
    pub notify: Option<bool>,
    /// Which new episodes are downloaded.
    pub downloads: Option<EpisodeDownloads>,
}

/// An episode as its store lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowEpisode {
    /// The store's id for it.
    pub product_id: String,
    /// Its title.
    pub title: String,
    /// `full`, `trailer` or `bonus`.
    pub kind: &'static str,
    /// Its season, from 1; 0 when the show does not say.
    pub season: u32,
    /// Its number, from 1; 0 when the show does not say.
    pub number: u32,
    /// When it was published, when known.
    pub published_at: Option<DateTime<Utc>>,
    /// Its length in milliseconds; 0 when unknown.
    pub duration_ms: u64,
    /// Its own web page, when it has one.
    pub url: Option<String>,
    /// The store's record of it as JSON, at most
    /// [`MAX_EPISODE_RECORD_BYTES`].
    pub record: String,
}

impl ShowEpisode {
    /// SHA-256, in hex, of everything the store said of the episode.
    fn fingerprint(&self) -> String {
        let mut hash = Sha256::new();
        for part in [
            self.kind,
            &self.season.to_string(),
            &self.number.to_string(),
            &stamp_or_empty(self.published_at),
            &self.duration_ms.to_string(),
            self.url.as_deref().unwrap_or_default(),
            &self.record,
        ] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        hex::encode(hash.finalize())
    }
}

/// An episode as the library keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEpisode {
    /// The store's id for it.
    pub product_id: String,
    /// Its title.
    pub title: String,
    /// When it was published, when known.
    pub published_at: Option<DateTime<Utc>>,
    /// The store's record of it as JSON.
    pub record: String,
}

/// The show an episode belongs to, as its store needs it named to fetch the
/// episode.
pub struct EpisodeOrigin {
    /// The store's id for the show.
    pub show_product_id: String,
    /// The show's address, for a store that finds shows by address.
    pub address: Option<Zeroizing<String>>,
}

/// What a stored episode is compared by.
#[derive(sea_orm::FromQueryResult)]
struct StoredFingerprint {
    /// The store's id for it.
    product_id: String,
    /// See [`ShowEpisode::fingerprint`].
    fingerprint: String,
}

/// `at` as the tables here store a time: UTC to the microsecond, so stored
/// times sort as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// [`stamp`], or `''` for no time.
fn stamp_or_empty(at: Option<DateTime<Utc>>) -> String {
    at.map(stamp).unwrap_or_default()
}

/// A stored time; `None` for `''` and for a malformed one.
fn read_stamp(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// The [`FollowedShow`] a stored row reads as.
fn show_of(m: followed_shows::Model) -> FollowedShow {
    FollowedShow {
        id: m.id,
        plugin_key: m.plugin_key,
        product_id: m.product_id,
        source: m.source,
        title: m.title,
        site: m.site,
        website: m.website,
        token: m.token,
        // A malformed time reads as due now.
        next_check_at: read_stamp(&m.next_check_at).unwrap_or_default(),
        checked_at: m.checked_at.as_deref().and_then(read_stamp),
        failures: u32::try_from(m.failures).unwrap_or(0),
        problem: ShowProblem::parse(&m.problem),
        ended: m.ended != 0,
    }
}

/// The [`ShowFollow`] a stored row reads as.
fn follow_of(m: show_follows::Model) -> ShowFollow {
    ShowFollow {
        subject_key: m.subject_key,
        identity_id: m.identity_id,
        show_id: m.show_id,
        notify: m.notify != 0,
        // The CHECK keeps other spellings out; none downloads nothing.
        downloads: EpisodeDownloads::parse(&m.downloads).unwrap_or(EpisodeDownloads::None),
        created_at: read_stamp(&m.created_at).unwrap_or_default(),
    }
}

/// The [`StoredEpisode`] a stored row reads as.
fn episode_of(m: show_episodes::Model) -> StoredEpisode {
    StoredEpisode {
        product_id: m.product_id,
        title: m.title,
        published_at: read_stamp(&m.published_at),
        record: m.record,
    }
}

/// Shows somebody follows.
const HAS_FOLLOWER: &str =
    "EXISTS (SELECT 1 FROM show_follows WHERE show_follows.show_id = followed_shows.id)";

/// A store the library has a show of.
#[derive(sea_orm::FromQueryResult)]
struct ShowStore {
    /// PluginKey of the storefront.
    plugin_key: String,
    /// Display alias its library account is named after.
    source: String,
}

/// Matches the available holding of a followed show's episode whose audio the
/// library does not have.
const EPISODE_TO_FETCH: &str = "EXISTS (SELECT 1 FROM store_listings \
     JOIN show_episodes ON show_episodes.product_id = store_listings.product_id \
     JOIN followed_shows ON followed_shows.id = show_episodes.show_id \
     AND followed_shows.plugin_key = store_listings.plugin_key \
     WHERE store_listings.id = holdings.listing_id \
     AND NOT EXISTS (SELECT 1 FROM edition_acquisitions \
     WHERE edition_acquisitions.edition_id = store_listings.edition_id \
     AND edition_acquisitions.status = 'acquired'))";

impl LibraryStore {
    /// The show `id` names.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn followed_show(&self, id: &str) -> Result<Option<FollowedShow>> {
        let row = followed_shows::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(row.map(show_of))
    }

    /// The show a store lists as `product_id`, when the library knows it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn followed_show_of(
        &self,
        plugin_key: &str,
        product_id: &str,
    ) -> Result<Option<FollowedShow>> {
        let row = followed_shows::Entity::find()
            .filter(followed_shows::Column::PluginKey.eq(plugin_key))
            .filter(followed_shows::Column::ProductId.eq(product_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(row.map(show_of))
    }

    /// Records a show, with its address sealed in the same batch; one the
    /// library knows already keeps its row and its address.
    ///
    /// # Arguments
    ///
    /// * `show` - The show as its first page described it.
    /// * `now` - When it is due: at once, so the first reading reads
    ///   whatever the first page left out.
    ///
    /// # Errors
    ///
    /// Returns the sealing or database error.
    pub async fn add_followed_show(
        &self,
        show: &NewShow<'_>,
        now: DateTime<Utc>,
    ) -> Result<FollowedShow> {
        let id = Uuid::new_v4().to_string();
        let now = stamp(now);
        let mut statements = vec![batch::exec(
            "INSERT OR IGNORE INTO followed_shows \
             (id, plugin_key, product_id, source, title, site, token, next_check_at, \
              failures, problem, ended, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, '', ?, 0, '', 0, ?, ?)",
            vec![
                batch::text(&id),
                batch::text(show.plugin_key),
                batch::text(show.product_id),
                batch::text(show.source),
                batch::text(show.title),
                batch::text(show.site),
                batch::text(&now),
                batch::text(&now),
                batch::text(&now),
            ],
        )];
        if let Some(address) = show.address {
            let sealed = sealed_address(show.plugin_key, &id, address)?;
            // Only for the row above: a show already known has its own.
            statements.push(batch::guarded(
                batch::exec(
                    "INSERT INTO encrypted_secrets (\
                     kind, provider, account_type, account_id, name, format, ciphertext, \
                     kdf_algorithm, kdf_salt, kdf_m_cost, kdf_t_cost, kdf_p_cost, \
                     cipher_algorithm, cipher_nonce, created_at, updated_at\
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    vec![
                        batch::text(&sealed.kind),
                        batch::text_opt(sealed.provider.as_deref()),
                        batch::text(&sealed.account_type),
                        batch::text_opt(sealed.account_id.as_deref()),
                        batch::text(&sealed.name),
                        batch::text(&sealed.format),
                        batch::blob(&sealed.ciphertext),
                        batch::text_opt(sealed.kdf_algorithm.as_deref()),
                        batch::blob_opt(sealed.kdf_salt.as_deref()),
                        batch::int_opt(sealed.kdf_m_cost.map(i64::from)),
                        batch::int_opt(sealed.kdf_t_cost.map(i64::from)),
                        batch::int_opt(sealed.kdf_p_cost.map(i64::from)),
                        batch::text_opt(sealed.cipher_algorithm.as_deref()),
                        batch::blob_opt(sealed.cipher_nonce.as_deref()),
                        batch::text(&now),
                        batch::text(&now),
                    ],
                ),
                "EXISTS (SELECT 1 FROM followed_shows WHERE id = ?)",
                &[batch::text(&id)],
            )?);
        }
        let operation_id = format!("show-add-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        self.followed_show_of(show.plugin_key, show.product_id)
            .await?
            .ok_or_else(|| LibraryError::Other(anyhow::anyhow!("a new show was not stored")))
    }

    /// Where a show is read from; `None` for one its store knows by product
    /// id. The caller keeps it out of logs before using it.
    ///
    /// # Errors
    ///
    /// Returns the database error, or an error when the address does not
    /// unseal.
    pub async fn show_address(&self, show: &FollowedShow) -> Result<Option<Zeroizing<String>>> {
        let Some(record) = get_secret(
            &self.db,
            secret_kind::SHOW_ADDRESS,
            Some(&show.plugin_key),
            secret_account_type::OPERATOR,
            Some(&show.id),
            SHOW_ADDRESS_NAME,
        )
        .await?
        else {
            return Ok(None);
        };
        let plain = Zeroizing::new(unseal_secret(&record)?);
        let address = std::str::from_utf8(&plain)
            .map_err(|_| LibraryError::Invalid("a show's stored address is not text".into()))?;
        Ok(Some(Zeroizing::new(address.to_owned())))
    }

    /// Moves a show to `address`, on `site`: the show said it is there for
    /// good.
    ///
    /// # Errors
    ///
    /// Returns the sealing or database error.
    pub async fn move_show(&self, show: &FollowedShow, address: &str, site: &str) -> Result<()> {
        let sealed = sealed_address(&show.plugin_key, &show.id, address)?;
        upsert_secret(&self.db, &sealed).await?;
        let statement = batch::exec(
            "UPDATE followed_shows SET site = ?, updated_at = ? WHERE id = ?",
            vec![
                batch::text(site),
                batch::text(&stamp(Utc::now())),
                batch::text(&show.id),
            ],
        );
        self.run_show_batch("show-move", vec![statement]).await
    }

    /// PluginKeys of the stores with a followed show due by `now`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn stores_with_due_shows(&self, now: DateTime<Utc>) -> Result<BTreeSet<String>> {
        let keys: Vec<String> = followed_shows::Entity::find()
            .select_only()
            .distinct()
            .filter(followed_shows::Column::NextCheckAt.lte(stamp(now)))
            .filter(sea_orm::sea_query::Expr::cust(HAS_FOLLOWER))
            .into_column(followed_shows::Column::PluginKey)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(keys.into_iter().collect())
    }

    /// The followed shows of one store due by `now`, longest due first.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store.
    /// * `now` - The time.
    /// * `limit` - Most shows.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn due_shows(
        &self,
        plugin_key: &str,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<FollowedShow>> {
        let rows = read_keyset_limit(
            self,
            followed_shows::Entity::find()
                .filter(followed_shows::Column::PluginKey.eq(plugin_key))
                .filter(followed_shows::Column::NextCheckAt.lte(stamp(now)))
                .filter(sea_orm::sea_query::Expr::cust(HAS_FOLLOWER)),
            &[
                followed_shows::Column::NextCheckAt,
                followed_shows::Column::Id,
            ],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        Ok(rows.into_iter().map(show_of).collect())
    }

    /// Records that a show was read to its end.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn finish_show_read(&self, id: &str, read: &ShowRead<'_>) -> Result<()> {
        let now = stamp(Utc::now());
        let mut set = String::from(
            "token = ?, next_check_at = ?, checked_at = ?, failures = 0, problem = '', \
             ended = ?, updated_at = ?",
        );
        let mut params = vec![
            batch::text(read.token),
            batch::text(&stamp(read.next_check_at)),
            batch::text(&now),
            batch::int(i64::from(read.ended)),
            batch::text(&now),
        ];
        if let Some(title) = read.title {
            set.push_str(", title = ?, website = ?");
            params.push(batch::text(title));
            params.push(batch::text_opt(read.website));
        }
        params.push(batch::text(id));
        let statement = batch::exec(
            &format!("UPDATE followed_shows SET {set} WHERE id = ?"),
            params,
        );
        self.run_show_batch("show-read", vec![statement]).await
    }

    /// Records that a show could not be read, and when to try again.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn fail_show_read(
        &self,
        id: &str,
        problem: ShowProblem,
        next_check_at: DateTime<Utc>,
    ) -> Result<()> {
        let now = stamp(Utc::now());
        let statement = batch::exec(
            "UPDATE followed_shows SET failures = failures + 1, problem = ?, \
             next_check_at = ?, checked_at = ?, updated_at = ? WHERE id = ?",
            vec![
                batch::text(problem.as_str()),
                batch::text(&stamp(next_check_at)),
                batch::text(&now),
                batch::text(&now),
                batch::text(id),
            ],
        );
        self.run_show_batch("show-failed", vec![statement]).await
    }

    /// Puts a show's next reading at `at`, without counting a failure: its
    /// store asked to be left alone until then.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn defer_show(&self, id: &str, at: DateTime<Utc>) -> Result<()> {
        let statement = batch::exec(
            "UPDATE followed_shows SET next_check_at = ?, updated_at = ? WHERE id = ?",
            vec![
                batch::text(&stamp(at)),
                batch::text(&stamp(Utc::now())),
                batch::text(id),
            ],
        );
        self.run_show_batch("show-defer", vec![statement]).await
    }

    /// Runs `statements` as one batch and tells open pages the library
    /// changed.
    async fn run_show_batch(
        &self,
        what: &str,
        mut statements: Vec<bookclerk_plugin_abi::TypedDbStatement>,
    ) -> Result<()> {
        statements.push(live::bump(LiveTopic::Library));
        let operation_id = format!("{what}-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Follows a show, or changes what a follower wants of it.
    ///
    /// # Arguments
    ///
    /// * `subject` - Who follows.
    /// * `identity_id` - Their portal identity; `None` for the operator.
    /// * `show_id` - The show's id here.
    /// * `choice` - What they want.
    ///
    /// # Returns
    ///
    /// The follow now, and what it was before (`None` when it is new).
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] past [`MAX_FOLLOWED_SHOWS`]; the database
    /// error otherwise.
    pub async fn set_show_follow(
        &self,
        subject: &DiscoverSubject,
        identity_id: Option<i64>,
        show_id: &str,
        choice: ShowFollowChoice,
    ) -> Result<(ShowFollow, Option<ShowFollow>)> {
        let subject_key = subject.key();
        let before = self.show_follow(subject, show_id).await?;
        if before.is_none() && self.show_follow_count(&subject_key).await? >= MAX_FOLLOWED_SHOWS {
            return Err(LibraryError::Invalid(format!(
                "a person follows at most {MAX_FOLLOWED_SHOWS} shows"
            )));
        }
        let now = Utc::now();
        let follow = ShowFollow {
            subject_key: subject_key.clone(),
            identity_id: identity_id.or(before.as_ref().and_then(|f| f.identity_id)),
            show_id: show_id.to_string(),
            notify: choice
                .notify
                .unwrap_or_else(|| before.as_ref().is_none_or(|f| f.notify)),
            downloads: choice
                .downloads
                .unwrap_or_else(|| before.as_ref().map_or(EpisodeDownloads::New, |f| f.downloads)),
            created_at: before.as_ref().map_or(now, |f| f.created_at),
        };
        let stamped = stamp(now);
        // The update, then the insert: canonical SQL has no upsert that
        // changes a row. Whichever of two first follows lands second only
        // changes what is wanted.
        let statements = vec![
            batch::exec(
                "UPDATE show_follows SET identity_id = ?, notify = ?, downloads = ?, \
                 updated_at = ? WHERE subject_key = ? AND show_id = ?",
                vec![
                    batch::int_opt(follow.identity_id),
                    batch::int(i64::from(follow.notify)),
                    batch::text(follow.downloads.as_str()),
                    batch::text(&stamped),
                    batch::text(&subject_key),
                    batch::text(show_id),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO show_follows \
                 (subject_key, show_id, identity_id, notify, downloads, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
                vec![
                    batch::text(&subject_key),
                    batch::text(show_id),
                    batch::int_opt(follow.identity_id),
                    batch::int(i64::from(follow.notify)),
                    batch::text(follow.downloads.as_str()),
                    batch::text(&stamped),
                    batch::text(&stamped),
                ],
            ),
        ];
        self.run_show_batch("show-follow", statements).await?;
        Ok((follow, before))
    }

    /// `subject`'s follow of a show.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn show_follow(
        &self,
        subject: &DiscoverSubject,
        show_id: &str,
    ) -> Result<Option<ShowFollow>> {
        let row = show_follows::Entity::find_by_id((subject.key(), show_id.to_string()))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(row.map(follow_of))
    }

    /// How many shows `subject_key` follows.
    async fn show_follow_count(&self, subject_key: &str) -> Result<usize> {
        use sea_orm::PaginatorTrait as _;
        let count = show_follows::Entity::find()
            .filter(show_follows::Column::SubjectKey.eq(subject_key))
            .count(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    /// Stops `subject` following a show. The show stays, with what the
    /// library downloaded of it; it is read again only once somebody
    /// follows it.
    ///
    /// # Returns
    ///
    /// Whether they followed it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn remove_show_follow(
        &self,
        subject: &DiscoverSubject,
        show_id: &str,
    ) -> Result<bool> {
        let statements = vec![
            batch::exec(
                "DELETE FROM show_follows WHERE subject_key = ? AND show_id = ?",
                vec![batch::text(&subject.key()), batch::text(show_id)],
            ),
            live::bump(LiveTopic::Library),
        ];
        let operation_id = format!("show-unfollow-{}", Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// The shows `subject` follows, by name.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn shows_followed_by(
        &self,
        subject: &DiscoverSubject,
    ) -> Result<Vec<(FollowedShow, ShowFollow)>> {
        let follows = read_keyset(
            self,
            show_follows::Entity::find()
                .filter(show_follows::Column::SubjectKey.eq(subject.key())),
            &[show_follows::Column::ShowId],
        )
        .await?;
        let ids: Vec<String> = follows.iter().map(|f| f.show_id.clone()).collect();
        let mut shows: BTreeMap<String, FollowedShow> =
            find_chunked::<followed_shows::Entity, _>(self, &ids, |part| {
                followed_shows::Entity::find()
                    .filter(followed_shows::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.id.clone(), show_of(row)))
            .collect();
        let mut out: Vec<(FollowedShow, ShowFollow)> = follows
            .into_iter()
            .filter_map(|row| Some((shows.remove(&row.show_id)?, follow_of(row))))
            .collect();
        out.sort_by_cached_key(|(show, _)| (show.title.to_lowercase(), show.id.clone()));
        Ok(out)
    }

    /// Everybody who follows a show.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn show_followers(&self, show_id: &str) -> Result<Vec<ShowFollow>> {
        let rows = read_keyset(
            self,
            show_follows::Entity::find().filter(show_follows::Column::ShowId.eq(show_id)),
            &[show_follows::Column::SubjectKey],
        )
        .await?;
        Ok(rows.into_iter().map(follow_of).collect())
    }

    /// Writes the episodes of one page of a show; one that did not change
    /// since costs no write.
    ///
    /// # Arguments
    ///
    /// * `show_id` - The show's id here.
    /// * `episodes` - The episodes, each id once.
    ///
    /// # Returns
    ///
    /// The product ids the library had not seen before, in the page's order.
    ///
    /// # Errors
    ///
    /// Returns the database error; batches before the failed one stay.
    pub async fn save_show_episodes(
        &self,
        show_id: &str,
        episodes: &[ShowEpisode],
    ) -> Result<Vec<String>> {
        let ids: Vec<String> = episodes.iter().map(|e| e.product_id.clone()).collect();
        let known: BTreeMap<String, String> = self.episode_fingerprints(show_id, &ids).await?;
        let now = stamp(Utc::now());
        let mut batches = WriteBatches::new(self.db_capabilities(), "show episode")
            .folding_repeats(self.db_capabilities());
        let mut added = Vec::new();
        for episode in episodes {
            let fingerprint = episode.fingerprint();
            let old = known.get(&episode.product_id);
            if old == Some(&fingerprint) {
                continue;
            }
            let mut params = vec![
                batch::text(&episode.title),
                batch::text(episode.kind),
                batch::int(i64::from(episode.season)),
                batch::int(i64::from(episode.number)),
                batch::text(&stamp_or_empty(episode.published_at)),
                batch::int(i64::try_from(episode.duration_ms).unwrap_or(0)),
                batch::text_opt(episode.url.as_deref()),
                batch::text(&episode.record),
                batch::text(&fingerprint),
                batch::text(&now),
                batch::text(show_id),
                batch::text(&episode.product_id),
            ];
            let statement = if old.is_some() {
                batch::exec(
                    "UPDATE show_episodes SET title = ?, kind = ?, season = ?, number = ?, \
                     published_at = ?, duration_ms = ?, url = ?, record = ?, fingerprint = ?, \
                     updated_at = ? WHERE show_id = ? AND product_id = ?",
                    params,
                )
            } else {
                added.push(episode.product_id.clone());
                params.push(batch::text(&now));
                batch::exec(
                    "INSERT OR IGNORE INTO show_episodes \
                     (title, kind, season, number, published_at, duration_ms, url, record, \
                      fingerprint, updated_at, show_id, product_id, first_seen_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params,
                )
            };
            if let Some(full) = batches.push(statement)? {
                self.run_episode_batch(full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_episode_batch(last).await?;
        }
        Ok(added)
    }

    /// Runs one batch of episode writes.
    async fn run_episode_batch(
        &self,
        statements: Vec<bookclerk_plugin_abi::TypedDbStatement>,
    ) -> Result<()> {
        let operation_id = format!("show-episodes-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The stored fingerprint of each of `ids` the library knows. Reads
    /// neither records nor titles, so a page of them stays small.
    async fn episode_fingerprints(
        &self,
        show_id: &str,
        ids: &[String],
    ) -> Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        let width = self.wide_lookup_chunk().min(200);
        for part in ids.chunks(width) {
            // Named, not a tuple: a row's columns come back sorted by name.
            let rows: Vec<StoredFingerprint> = show_episodes::Entity::find()
                .select_only()
                .column(show_episodes::Column::ProductId)
                .column(show_episodes::Column::Fingerprint)
                .filter(show_episodes::Column::ShowId.eq(show_id))
                .filter(show_episodes::Column::ProductId.is_in(part.iter().cloned()))
                .into_model()
                .all(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            out.extend(rows.into_iter().map(|row| (row.product_id, row.fingerprint)));
        }
        Ok(out)
    }

    /// The newest `limit` episodes of a show, trailers left out, newest
    /// first; those without a date come last.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn newest_show_episodes(
        &self,
        show_id: &str,
        limit: u64,
    ) -> Result<Vec<StoredEpisode>> {
        let rows = read_keyset_limit(
            self,
            show_episodes::Entity::find()
                .filter(show_episodes::Column::ShowId.eq(show_id))
                .filter(show_episodes::Column::Kind.ne("trailer")),
            &[
                show_episodes::Column::PublishedAt,
                show_episodes::Column::ProductId,
            ],
            KeyOrder::Descending,
            limit,
        )
        .await?;
        Ok(rows.into_iter().map(episode_of).collect())
    }

    /// When the newest episode the library knows of a show was published;
    /// `None` for a show with no dated episode.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn newest_episode_at(&self, show_id: &str) -> Result<Option<DateTime<Utc>>> {
        let newest: Option<String> = show_episodes::Entity::find()
            .select_only()
            .filter(show_episodes::Column::ShowId.eq(show_id))
            .order_by_desc(show_episodes::Column::PublishedAt)
            .limit(1)
            .into_column(show_episodes::Column::PublishedAt)
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(newest.as_deref().and_then(read_stamp))
    }

    /// Those of `product_ids` a show lists, newest first.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn show_episodes(
        &self,
        show_id: &str,
        product_ids: &[String],
    ) -> Result<Vec<StoredEpisode>> {
        let mut rows = find_chunked_paged::<show_episodes::Entity, _>(
            self,
            product_ids,
            &[show_episodes::Column::ProductId],
            |part| {
                show_episodes::Entity::find()
                    .filter(show_episodes::Column::ShowId.eq(show_id))
                    .filter(show_episodes::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        rows.sort_by(|a, b| {
            (&b.published_at, &b.product_id).cmp(&(&a.published_at, &a.product_id))
        });
        Ok(rows.into_iter().map(episode_of).collect())
    }

    /// The show a store's episode belongs to, with the show's address, for
    /// the store's download call. The caller keeps the address out of logs
    /// before using it.
    ///
    /// # Returns
    ///
    /// `None` when no show the library follows lists the episode.
    ///
    /// # Errors
    ///
    /// Returns the database error, or an error when the address does not
    /// unseal.
    pub async fn origin_of_episode(
        &self,
        plugin_key: &str,
        product_id: &str,
    ) -> Result<Option<EpisodeOrigin>> {
        // Product ids are unique within a store, not between stores.
        let shows: Vec<String> = show_episodes::Entity::find()
            .select_only()
            .filter(show_episodes::Column::ProductId.eq(product_id))
            .order_by_asc(show_episodes::Column::ShowId)
            .into_column(show_episodes::Column::ShowId)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        for id in shows {
            let Some(show) = self.followed_show(&id).await? else {
                continue;
            };
            if show.plugin_key == plugin_key {
                let address = self.show_address(&show).await?;
                return Ok(Some(EpisodeOrigin {
                    show_product_id: show.product_id,
                    address,
                }));
            }
        }
        Ok(None)
    }

    /// The stores whose shows the library has.
    ///
    /// # Returns
    ///
    /// Each store's PluginKey and display alias.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn stores_with_shows(&self) -> Result<BTreeSet<(String, String)>> {
        let stores = followed_shows::Entity::find()
            .select_only()
            .distinct()
            .column(followed_shows::Column::PluginKey)
            .column(followed_shows::Column::Source)
            .into_model::<ShowStore>()
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(stores
            .into_iter()
            .map(|store| (store.plugin_key, store.source))
            .collect())
    }

    /// Whether a store account holds an episode of a followed show whose
    /// audio the library does not have yet.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store.
    /// * `account_id` - The account.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn has_show_episode_to_fetch(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<bool> {
        let one: Vec<String> = holdings::Entity::find()
            .select_only()
            .filter(holdings::Column::PluginKey.eq(plugin_key))
            .filter(holdings::Column::AccountId.eq(account_id))
            .filter(holdings::Column::Access.eq("available"))
            .filter(sea_orm::sea_query::Expr::cust(EPISODE_TO_FETCH))
            .limit(1)
            .into_column(holdings::Column::Id)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(!one.is_empty())
    }

    /// The works of a store's products the library has listed.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store.
    /// * `product_ids` - The store's ids.
    ///
    /// # Returns
    ///
    /// Product id to work id; a product with no listing is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_of_products(
        &self,
        plugin_key: &str,
        product_ids: &[String],
    ) -> Result<BTreeMap<String, String>> {
        let products: Vec<(String, String)> = product_ids
            .iter()
            .map(|id| (plugin_key.to_string(), id.clone()))
            .collect();
        let listings = self.listings_of_products(&products).await?;
        let works = self
            .works_of_editions(listings.iter().map(|l| l.edition_id.clone()).collect())
            .await?;
        Ok(listings
            .into_iter()
            .filter_map(|l| Some((l.product_id, works.get(&l.edition_id)?.clone())))
            .collect())
    }
}

/// A show's address, sealed for its row.
fn sealed_address(
    plugin_key: &str,
    show_id: &str,
    address: &str,
) -> Result<crate::secrets::EncryptedSecretRecord> {
    Ok(build_sealed_record(
        address.as_bytes(),
        secret_kind::SHOW_ADDRESS,
        plugin_key,
        secret_account_type::OPERATOR,
        show_id,
        SHOW_ADDRESS_NAME,
    )?)
}
