//! Frozen themes: the looks the library uses, or used until lately
//! (`docs/plugins/themes.md`).
//!
//! A theme is frozen when an administrator chooses it, so the look stays
//! the same whatever happens to the package. A frozen theme is named by its
//! digest and never changes. One that is no longer used is kept for
//! [`THEME_RETENTION_DAYS`], so whatever still names it can be shown again.

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::{now_str, LibraryStore};
use crate::entities::{theme_logos, theme_revisions};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Days a frozen theme is kept after it was last in use.
pub const THEME_RETENTION_DAYS: i64 = 30;

/// A frozen theme as the library stores it. The library does not read the
/// document; `bookclerk_theme::Theme::from_json` checks it again on the way
/// out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTheme {
    /// SHA-256 of `document_json`, in lower-case hex.
    pub revision: String,
    /// Plugin key of the package it came from.
    pub plugin_key: String,
    /// Version of that package.
    pub plugin_version: String,
    /// The frozen theme.
    pub document_json: String,
    /// Its logo files by slot name (`light`, `dark`); empty without a logo.
    pub logos: Vec<(String, Vec<u8>)>,
}

impl LibraryStore {
    /// Stores a frozen theme and marks it as in use now. A copy that is
    /// there already is written again, which repairs a damaged one.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    pub async fn store_theme(&self, theme: &StoredTheme) -> Result<()> {
        let mut statements = vec![
            batch::exec(
                "INSERT OR IGNORE INTO theme_revisions \
                 (revision, plugin_key, plugin_version, document_json, last_used_at) \
                 VALUES (?, ?, ?, ?, ?)",
                vec![
                    batch::text(&theme.revision),
                    batch::text(&theme.plugin_key),
                    batch::text(&theme.plugin_version),
                    batch::text(&theme.document_json),
                    batch::text(&now_str()),
                ],
            ),
            batch::exec(
                "UPDATE theme_revisions SET plugin_key = ?, plugin_version = ?, \
                 document_json = ?, last_used_at = ? WHERE revision = ?",
                vec![
                    batch::text(&theme.plugin_key),
                    batch::text(&theme.plugin_version),
                    batch::text(&theme.document_json),
                    batch::text(&now_str()),
                    batch::text(&theme.revision),
                ],
            ),
            batch::exec(
                "DELETE FROM theme_logos WHERE revision = ?",
                vec![batch::text(&theme.revision)],
            ),
        ];
        statements.extend(theme.logos.iter().map(|(slot, png)| {
            batch::exec(
                "INSERT INTO theme_logos (revision, slot, png) VALUES (?, ?, ?)",
                vec![
                    batch::text(&theme.revision),
                    batch::text(slot),
                    batch::blob(png),
                ],
            )
        }));
        self.execute_host_batch(batch::request(
            &format!("theme-store-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// Marks a stored theme as in use now, which starts its retention over.
    fn touch_theme(revision: &str) -> bookclerk_plugin_abi::TypedDbStatement {
        batch::exec(
            "UPDATE theme_revisions SET last_used_at = ? WHERE revision = ?",
            vec![batch::text(&now_str()), batch::text(revision)],
        )
    }

    /// Reads a stored theme.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn stored_theme(&self, revision: &str) -> Result<Option<StoredTheme>> {
        let Some(row) = theme_revisions::Entity::find_by_id(revision.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let logos = theme_logos::Entity::find()
            .filter(theme_logos::Column::Revision.eq(revision))
            .order_by_asc(theme_logos::Column::Slot)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(Some(StoredTheme {
            revision: row.revision,
            plugin_key: row.plugin_key,
            plugin_version: row.plugin_version,
            document_json: row.document_json,
            logos: logos.into_iter().map(|row| (row.slot, row.png)).collect(),
        }))
    }

    /// Starts the retention of a theme that is being replaced, and drops
    /// the themes whose retention is over.
    ///
    /// # Arguments
    ///
    /// * `replaced` - The theme that was in use until now, if any.
    /// * `current` - The theme in use, which is never dropped.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    pub async fn retire_themes(
        &self,
        replaced: Option<&str>,
        current: Option<&str>,
    ) -> Result<()> {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(THEME_RETENTION_DAYS))
            .to_rfc3339();
        let current = current.unwrap_or_default();
        let mut statements: Vec<_> = replaced.map(Self::touch_theme).into_iter().collect();
        statements.push(batch::exec(
            "DELETE FROM theme_logos WHERE revision IN \
             (SELECT revision FROM theme_revisions WHERE last_used_at < ? AND revision <> ?)",
            vec![batch::text(&cutoff), batch::text(current)],
        ));
        statements.push(batch::exec(
            "DELETE FROM theme_revisions WHERE last_used_at < ? AND revision <> ?",
            vec![batch::text(&cutoff), batch::text(current)],
        ));
        self.execute_host_batch(batch::request(
            &format!("theme-retire-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{sqlite, Profile};

    /// A stored theme named `revision` with both logos.
    fn theme(revision: &str) -> StoredTheme {
        StoredTheme {
            revision: revision.into(),
            plugin_key: "path:/themes/night#night".into(),
            plugin_version: "1.0.0".into(),
            document_json: "{}".into(),
            // The largest a logo may be, so every profile proves it fits.
            logos: vec![
                ("dark".into(), vec![1; 32 * 1024]),
                ("light".into(), vec![2; 32 * 1024]),
            ],
        }
    }

    /// Makes `revision` look unused for `days`.
    async fn age(store: &LibraryStore, revision: &str, days: i64) {
        let then = (chrono::Utc::now() - chrono::Duration::days(days))
            .to_rfc3339();
        let statement = batch::exec(
            "UPDATE theme_revisions SET last_used_at = ? WHERE revision = ?",
            vec![batch::text(&then), batch::text(revision)],
        );
        store
            .execute_host_batch(batch::request(&format!("age-{revision}-{days}"), vec![statement]))
            .await
            .unwrap();
    }

    /// A theme comes back as stored, storing it again changes nothing, and
    /// only one that is neither in use nor within its retention is dropped.
    #[tokio::test]
    async fn themes_are_kept_while_used_and_a_while_after() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            assert_eq!(store.stored_theme("a").await.unwrap(), None);
            for revision in ["a", "b", "c"] {
                store.store_theme(&theme(revision)).await.unwrap();
                store.store_theme(&theme(revision)).await.unwrap();
                assert_eq!(
                    store.stored_theme(revision).await.unwrap(),
                    Some(theme(revision))
                );
                let mut damaged = theme(revision);
                damaged.document_json = "damaged".into();
                damaged.logos.pop();
                store.store_theme(&damaged).await.unwrap();
                store.store_theme(&theme(revision)).await.unwrap();
                assert_eq!(
                    store.stored_theme(revision).await.unwrap(),
                    Some(theme(revision))
                );
                age(&store, revision, THEME_RETENTION_DAYS + 1).await;
            }
            // `b` was in use until now, `c` is in use.
            store.retire_themes(Some("b"), Some("c")).await.unwrap();
            assert_eq!(store.stored_theme("a").await.unwrap(), None);
            assert!(store.stored_theme("b").await.unwrap().is_some());
            assert!(store.stored_theme("c").await.unwrap().is_some());
            age(&store, "b", THEME_RETENTION_DAYS - 1).await;
            store.retire_themes(None, None).await.unwrap();
            assert!(store.stored_theme("b").await.unwrap().is_some());
            assert_eq!(store.stored_theme("c").await.unwrap(), None);
        }
    }
}
