//! Cover fingerprints (`docs/adr/cover-fingerprints.md`): each processed
//! cover image's 64-bit perceptual hash, and which image each cover address
//! served when it was last processed.
//!
//! The hash itself is computed in the media worker
//! (`bookclerk_cover::CoverFingerprint`); this module only stores and finds
//! it. Two covers are compared by counting the bits their hashes differ in.
//! Near-duplicates are found without engine-specific SQL: the hash is split
//! into four 16-bit bands, each indexed, and two hashes at most three bits
//! apart share at least one band exactly, so an equality lookup on the
//! bands returns every such candidate (and some farther ones, which the
//! caller's distance check drops).
//!
//! Every write is one atomic batch through the database plugin.

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::{now_str, LibraryStore};
use crate::entities::{cover_fingerprints, cover_sources};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Most rows one page of a lookup reads.
pub const MAX_COVER_CANDIDATES: u64 = 200;

/// Most candidate rows one near-duplicate lookup reads, over every band and
/// page; past it [`NearCovers::complete`] is `false`.
pub const MAX_COVER_SCAN: usize = 2_000;

/// One image's stored fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverPrint {
    /// The 64-bit perceptual hash.
    pub fingerprint: u64,
    /// Width of the decoded image, in pixels; at least one.
    pub width: u32,
    /// Height of the decoded image, in pixels; at least one.
    pub height: u32,
}

impl CoverPrint {
    /// The four 16-bit bands of the hash, lowest bits first.
    #[must_use]
    pub const fn bands(self) -> [u16; 4] {
        let bytes = self.fingerprint.to_le_bytes();
        [
            u16::from_le_bytes([bytes[0], bytes[1]]),
            u16::from_le_bytes([bytes[2], bytes[3]]),
            u16::from_le_bytes([bytes[4], bytes[5]]),
            u16::from_le_bytes([bytes[6], bytes[7]]),
        ]
    }

    /// How many bits of the two hashes differ, 0 to 64.
    #[must_use]
    pub const fn distance(self, other: Self) -> u32 {
        (self.fingerprint ^ other.fingerprint).count_ones()
    }
}

/// A stored image found near another's hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearCover {
    /// Lowercase hex SHA-256 of the image.
    pub image_sha256: String,
    /// Its fingerprint.
    pub print: CoverPrint,
    /// Bits it differs from the hash looked up by.
    pub distance: u32,
}

/// How a recorded image becomes the one an address served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    /// The address moves to this image: it was just downloaded from there.
    Replace,
    /// The address gets this image only when it has none yet.
    IfMissing,
}

/// What [`LibraryStore::near_cover_fingerprints`] found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NearCovers {
    /// The images within the distance asked for, nearest first.
    pub covers: Vec<NearCover>,
    /// Whether every image sharing a band with the probe was measured;
    /// `false` when more than [`MAX_COVER_SCAN`] did, so some near image
    /// may be missing.
    pub complete: bool,
}

/// Whether `text` is a lowercase hex SHA-256 digest.
fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The bits of a stored hash column (the same 64 bits, read unsigned).
const fn stored_bits(stored: i64) -> u64 {
    u64::from_ne_bytes(stored.to_ne_bytes())
}

/// The column value that holds `bits` (the same 64 bits, read signed).
const fn bits_stored(bits: u64) -> i64 {
    i64::from_ne_bytes(bits.to_ne_bytes())
}

/// A stored row as a [`CoverPrint`]; `None` for values this build cannot
/// read (a size of zero or past `u32`).
fn print_of(row: &cover_fingerprints::Model) -> Option<CoverPrint> {
    Some(CoverPrint {
        fingerprint: stored_bits(row.fingerprint),
        width: u32::try_from(row.width).ok().filter(|side| *side > 0)?,
        height: u32::try_from(row.height).ok().filter(|side| *side > 0)?,
    })
}

impl LibraryStore {
    /// Records the fingerprint of the image whose SHA-256 is
    /// `image_sha256`, and, when the image came from a cover address, that
    /// the address (by its SHA-256) served it.
    ///
    /// An image's fingerprint never changes, so a second record of one
    /// image keeps the first; an address that now serves another image is
    /// moved to it.
    ///
    /// # Arguments
    ///
    /// * `image_sha256` - Lowercase hex SHA-256 of the image bytes hashed.
    /// * `print` - The fingerprint and the decoded size.
    /// * `url_sha256` - Lowercase hex SHA-256 of the cover's address, when
    ///   the image was downloaded from one.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a digest that is not lowercase
    /// hex SHA-256 or a zero size; otherwise the database error.
    pub async fn record_cover_fingerprint(
        &self,
        image_sha256: &str,
        print: CoverPrint,
        url_sha256: Option<&str>,
    ) -> Result<()> {
        self.record_print(image_sha256, print, url_sha256, Link::Replace)
            .await
    }

    /// Records a fingerprint as [`LibraryStore::record_cover_fingerprint`]
    /// does, but links the address to the image only when the address has
    /// no image yet: a backfill of an older cached copy never replaces what
    /// a fresher download recorded meanwhile.
    ///
    /// # Arguments
    ///
    /// * `image_sha256` - Lowercase hex SHA-256 of the image bytes hashed.
    /// * `print` - The fingerprint and the decoded size.
    /// * `url_sha256` - Lowercase hex SHA-256 of the cover's address.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a digest that is not lowercase
    /// hex SHA-256 or a zero size; otherwise the database error.
    pub async fn record_cover_fingerprint_if_unlinked(
        &self,
        image_sha256: &str,
        print: CoverPrint,
        url_sha256: &str,
    ) -> Result<()> {
        self.record_print(image_sha256, print, Some(url_sha256), Link::IfMissing)
            .await
    }

    /// Writes one fingerprint and, with `url_sha256`, the address's link as
    /// `link` says.
    ///
    /// # Errors
    ///
    /// As [`LibraryStore::record_cover_fingerprint`].
    async fn record_print(
        &self,
        image_sha256: &str,
        print: CoverPrint,
        url_sha256: Option<&str>,
        link: Link,
    ) -> Result<()> {
        if !is_sha256_hex(image_sha256) || url_sha256.is_some_and(|url| !is_sha256_hex(url)) {
            return Err(LibraryError::Invalid(
                "cover digests must be lowercase hex SHA-256".into(),
            ));
        }
        if print.width == 0 || print.height == 0 {
            return Err(LibraryError::Invalid("a cover has no pixels".into()));
        }
        let now = now_str();
        let [band0, band1, band2, band3] = print.bands();
        let mut statements = vec![batch::exec(
            "INSERT OR IGNORE INTO cover_fingerprints \
             (image_sha256, fingerprint, band0, band1, band2, band3, width, height, computed_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            vec![
                batch::text(image_sha256),
                batch::int(bits_stored(print.fingerprint)),
                batch::int(i64::from(band0)),
                batch::int(i64::from(band1)),
                batch::int(i64::from(band2)),
                batch::int(i64::from(band3)),
                batch::int(i64::from(print.width)),
                batch::int(i64::from(print.height)),
                batch::text(&now),
            ],
        )];
        if let (Some(url), Link::Replace) = (url_sha256, link) {
            // Canonical SQL-v1 has no `ON CONFLICT … DO UPDATE`: an existing
            // row is moved, then the insert adds a new one.
            statements.push(batch::exec(
                "UPDATE cover_sources SET image_sha256 = ?, seen_at = ? WHERE url_sha256 = ?",
                vec![
                    batch::text(image_sha256),
                    batch::text(&now),
                    batch::text(url),
                ],
            ));
        }
        if let Some(url) = url_sha256 {
            statements.push(batch::exec(
                "INSERT OR IGNORE INTO cover_sources (url_sha256, image_sha256, seen_at) \
                 VALUES (?, ?, ?)",
                vec![
                    batch::text(url),
                    batch::text(image_sha256),
                    batch::text(&now),
                ],
            ));
        }
        self.execute_host_batch(batch::request(
            &format!("cover-fingerprint-{image_sha256}-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// The fingerprint of the image whose SHA-256 is `image_sha256`.
    ///
    /// # Returns
    ///
    /// `None` when that image was never fingerprinted.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn cover_fingerprint(&self, image_sha256: &str) -> Result<Option<CoverPrint>> {
        Ok(cover_fingerprints::Entity::find_by_id(image_sha256.to_owned())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .as_ref()
            .and_then(print_of))
    }

    /// The image a cover address served when it was last processed, and
    /// its fingerprint.
    ///
    /// # Arguments
    ///
    /// * `url_sha256` - Lowercase hex SHA-256 of the cover's address.
    ///
    /// # Returns
    ///
    /// The image's SHA-256 and fingerprint; `None` when the address was
    /// never processed.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn cover_fingerprint_for_url(
        &self,
        url_sha256: &str,
    ) -> Result<Option<(String, CoverPrint)>> {
        let Some(source) = cover_sources::Entity::find_by_id(url_sha256.to_owned())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(self
            .cover_fingerprint(&source.image_sha256)
            .await?
            .map(|print| (source.image_sha256, print)))
    }

    /// Which of `url_sha256s` already name the image they served.
    ///
    /// # Arguments
    ///
    /// * `url_sha256s` - Lowercase hex SHA-256 digests of cover addresses;
    ///   read [`MAX_COVER_CANDIDATES`] at a time.
    ///
    /// # Returns
    ///
    /// The digests that have a `cover_sources` row.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn recorded_cover_urls(
        &self,
        url_sha256s: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        let chunk = usize::try_from(MAX_COVER_CANDIDATES).unwrap_or(usize::MAX);
        let mut recorded = std::collections::HashSet::new();
        for part in url_sha256s.chunks(chunk) {
            let rows = cover_sources::Entity::find()
                .filter(cover_sources::Column::UrlSha256.is_in(part.iter().cloned()))
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            recorded.extend(rows.into_iter().map(|row| row.url_sha256));
        }
        Ok(recorded)
    }

    /// Stored images whose hash is at most `max_distance` bits from
    /// `fingerprint`, nearest first.
    ///
    /// Only images sharing a 16-bit band with `fingerprint` are read, so
    /// every image within three bits is found; one farther away is found
    /// only when it happens to share a band. Each band is read in pages of
    /// [`MAX_COVER_CANDIDATES`] rows, ordered by image, until it runs out or
    /// [`MAX_COVER_SCAN`] rows have been read in all; a lookup cut short
    /// says so in [`NearCovers::complete`] rather than passing a prefix off
    /// as the whole answer.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn near_cover_fingerprints(
        &self,
        fingerprint: u64,
        max_distance: u32,
    ) -> Result<NearCovers> {
        let probe = CoverPrint {
            fingerprint,
            width: 1,
            height: 1,
        };
        let page = usize::try_from(MAX_COVER_CANDIDATES).unwrap_or(usize::MAX);
        let columns = [
            cover_fingerprints::Column::Band0,
            cover_fingerprints::Column::Band1,
            cover_fingerprints::Column::Band2,
            cover_fingerprints::Column::Band3,
        ];
        let mut seen = std::collections::HashSet::new();
        let mut covers = Vec::new();
        let mut scanned = 0usize;
        let mut complete = true;
        'bands: for (column, band) in columns.into_iter().zip(probe.bands()) {
            let mut after: Option<String> = None;
            loop {
                if scanned >= MAX_COVER_SCAN {
                    complete = false;
                    break 'bands;
                }
                let mut query = cover_fingerprints::Entity::find()
                    .filter(column.eq(i64::from(band)));
                if let Some(last) = &after {
                    query = query.filter(cover_fingerprints::Column::ImageSha256.gt(last.clone()));
                }
                let rows = query
                    .order_by_asc(cover_fingerprints::Column::ImageSha256)
                    .limit(MAX_COVER_CANDIDATES)
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?;
                scanned = scanned.saturating_add(rows.len());
                let full_page = rows.len() >= page;
                after = rows.last().map(|row| row.image_sha256.clone());
                for row in rows {
                    if !seen.insert(row.image_sha256.clone()) {
                        continue;
                    }
                    let Some(print) = print_of(&row) else {
                        continue;
                    };
                    let distance = print.distance(probe);
                    if distance <= max_distance {
                        covers.push(NearCover {
                            image_sha256: row.image_sha256,
                            print,
                            distance,
                        });
                    }
                }
                if !full_page {
                    break;
                }
            }
        }
        covers.sort_by(|a, b| {
            a.distance
                .cmp(&b.distance)
                .then_with(|| a.image_sha256.cmp(&b.image_sha256))
        });
        Ok(NearCovers { covers, complete })
    }
}
