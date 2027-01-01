//! What plugins look up through the `LIBRARY` binding: the library's books,
//! the names on them, how far their downloads are, and who holds them
//! (`docs/adr/plugin-library-bindings.md`).
//!
//! A lookup for one patron answers what that patron may see. One for nobody
//! answers the whole library, which is what the operator approved.

use std::collections::{BTreeSet, HashMap};

use bookclerk_plugin_abi::activity::BookName;
use bookclerk_plugin_abi::library::{CheckedHoldingQuery, CheckedPage};
use bookclerk_plugin_abi::{
    BookPage, BookSummary, DownloadEntry, DownloadFilter, DownloadPage, DownloadState,
    HoldingEntry, HoldingPage, LibraryBook, LibraryEdition, LibraryName, LibraryNameKind, NamePage,
    PluginError, MAX_ACTIVITY_CURSOR_BYTES,
};
use bookclerk_resolve::{HoldingAccess, IdentifierScheme, MediaKind, WorkKind};
use sea_orm::sea_query::{Condition, Expr, ExprTrait as _, Query, SelectStatement};
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};

use super::entity_pages::{BrowseKind, EntityBrowseCursor, PersonRole};
use super::library_index::{LibraryWorkRow, WorkCursor, WorkPageQuery, WorkScope, WorkSort};
use super::library_model::find_chunked;
use super::patron_activity::{refusal, unknown_book, FoundBook};
use super::patron_activity_lists::{unix_ms, PageOrder, Position};
use super::work_detail::{EditionDetail, WorkDetail};
use super::LibraryStore;
use crate::entities::{
    account_links, edition_acquisitions, editions, expressions, holdings, library_work_rows,
    portal_identities, store_listings, works,
};
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;

/// What a lookup answers a plugin.
type Answer<T> = std::result::Result<T, PluginError>;

/// Starts a cursor that names only the last row, for one whose sort key is
/// too long for a cursor. No other cursor has this character.
const ROW_CURSOR: &str = "row:";

/// Whether `cursor` is one a plugin can send back.
fn cursor_fits(cursor: &str) -> bool {
    u32::try_from(cursor.len()).is_ok_and(|bytes| bytes <= MAX_ACTIVITY_CURSOR_BYTES)
}

/// A stored count that is never negative.
fn count(stored: i64) -> Option<u64> {
    u64::try_from(stored).ok()
}

/// A kind of work in the plugin ABI's terms.
fn work_kind(kind: WorkKind) -> bookclerk_plugin_abi::WorkKind {
    match kind {
        WorkKind::Book => bookclerk_plugin_abi::WorkKind::Book,
        WorkKind::Podcast => bookclerk_plugin_abi::WorkKind::Podcast,
    }
}

/// A kind of medium in the plugin ABI's terms.
pub(super) fn media_kind(kind: MediaKind) -> bookclerk_plugin_abi::MediaKind {
    match kind {
        MediaKind::Audio => bookclerk_plugin_abi::MediaKind::Audio,
        MediaKind::Ebook => bookclerk_plugin_abi::MediaKind::Ebook,
        MediaKind::Print => bookclerk_plugin_abi::MediaKind::Print,
    }
}

/// A listed work as plugins see it.
#[must_use]
pub fn book_summary(row: LibraryWorkRow) -> BookSummary {
    BookSummary {
        added_at_unix_ms: unix_ms(&row.added_at),
        work_id: row.work_id,
        kind: work_kind(row.kind),
        title: row.title,
        authors: row.authors,
        series: row.series,
        series_position: row.series_position,
        length_minutes: row.length_minutes,
    }
}

/// A blurb without its markup: tags are dropped, those that end a line or a
/// paragraph leave a line break, and the common entities are decoded. A `<`
/// that opens no tag stays.
fn plain_text(blurb: &str) -> String {
    let mut text = String::with_capacity(blurb.len());
    let mut rest = blurb;
    // No tag closes after the last `>`, so nothing past it is searched for one.
    let last_close = blurb.rfind('>').map_or(0, |at| blurb.len() - at);
    while let Some(at) = rest.find('<') {
        if rest.len() - at <= last_close || last_close == 0 {
            break;
        }
        text.push_str(&rest[..at]);
        let inside = &rest[at + 1..];
        let opens = inside.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!');
        match opens.then(|| inside.find('>')).flatten() {
            Some(end) => {
                let name: String = inside[..end]
                    .trim_start_matches('/')
                    .chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect();
                let breaks = ["br", "p", "div", "li", "ul", "ol"]
                    .iter()
                    .any(|tag| name.eq_ignore_ascii_case(tag));
                if breaks && !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                rest = &inside[end + 1..];
            }
            None => {
                text.push('<');
                rest = inside;
            }
        }
    }
    text.push_str(rest);
    for (entity, character) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        // Last, so that an escaped entity stays one.
        ("&amp;", "&"),
    ] {
        text = text.replace(entity, character);
    }
    text.trim().to_owned()
}

/// Longest address of a cover, sample or store page a plugin is given, in
/// bytes.
const MAX_PUBLIC_URL_BYTES: usize = 2048;

/// Whether a plugin may pass on an address a store or a metadata source
/// gave: `https`, without sign-in data in it, and of a sensible length.
///
/// # Arguments
///
/// * `url` - The address, untrusted.
#[must_use]
pub fn is_public_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    // Readers disagree about these, so the host could be another for each.
    let clear = !url.contains(|c: char| c == '\\' || c.is_control());
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    url.len() <= MAX_PUBLIC_URL_BYTES
        && clear
        && !authority.is_empty()
        // The parser drops a space at the end instead of refusing it.
        && !authority.contains(|c: char| c == '@' || c.is_whitespace())
        && url::Url::parse(url).is_ok()
}

/// A stored cover address a plugin may pass on ([`is_public_url`]).
fn public_cover(url: String) -> Option<String> {
    is_public_url(&url).then_some(url)
}

/// An edition as plugins see it.
fn library_edition(edition: EditionDetail) -> LibraryEdition {
    let identifier = |scheme| {
        edition
            .identifiers
            .iter()
            .find(|id| id.scheme == scheme)
            .map(|id| id.value.clone())
    };
    LibraryEdition {
        asin: identifier(IdentifierScheme::Asin),
        isbn: identifier(IdentifierScheme::Isbn),
        edition_id: edition.id,
        title: edition.title,
        media_kind: media_kind(edition.media_kind),
        language: edition.language,
        duration_minutes: edition.duration_minutes.and_then(count),
        published_at: edition.published_at,
        cover_url: edition.cover_url.and_then(public_cover),
    }
}

/// What a stored acquire state is to a plugin; `None` for an edition nobody
/// asked to download.
fn download_state(stored: &str) -> Option<DownloadState> {
    match AcquireStatus::parse(stored)? {
        AcquireStatus::NotAcquired => None,
        AcquireStatus::Queued => Some(DownloadState::Queued),
        AcquireStatus::Downloading => Some(DownloadState::Downloading),
        AcquireStatus::Acquired => Some(DownloadState::Acquired),
        AcquireStatus::Error => Some(DownloadState::Failed),
    }
}

/// The stored acquire states a filter lets through.
fn stored_states(filter: DownloadFilter) -> Vec<&'static str> {
    let states: &[AcquireStatus] = match filter {
        DownloadFilter::All => &[
            AcquireStatus::Queued,
            AcquireStatus::Downloading,
            AcquireStatus::Acquired,
            AcquireStatus::Error,
        ],
        DownloadFilter::Queued => &[AcquireStatus::Queued],
        DownloadFilter::Downloading => &[AcquireStatus::Downloading],
        DownloadFilter::Acquired => &[AcquireStatus::Acquired],
        DownloadFilter::Failed => &[AcquireStatus::Error],
    };
    states.iter().map(|state| state.as_str()).collect()
}

/// The ids of a work's editions, and for a podcast those of its episodes.
fn editions_of(work_id: &str) -> SelectStatement {
    let works = Query::select()
        .column(works::Column::Id)
        .from(works::Entity)
        .cond_where(
            Condition::any()
                .add(works::Column::Id.eq(work_id))
                .add(works::Column::ParentWorkId.eq(work_id)),
        )
        .to_owned();
    let expressions = Query::select()
        .column(expressions::Column::Id)
        .from(expressions::Entity)
        .and_where(expressions::Column::WorkId.in_subquery(works))
        .to_owned();
    Query::select()
        .column(editions::Column::Id)
        .from(editions::Entity)
        .and_where(editions::Column::ExpressionId.in_subquery(expressions))
        .to_owned()
}

/// Whether `scope` hides a series or person by name: a person named in a
/// rule about either role is hidden in both, though a book they are in by
/// the other one may stay.
fn hides_name(scope: Option<&WorkScope>, kind: LibraryNameKind, name: &str) -> bool {
    scope.is_some_and(|scope| match kind {
        LibraryNameKind::Series => scope.hides_series(name),
        LibraryNameKind::Author | LibraryNameKind::Narrator => scope.hides_person(name),
    })
}

impl LibraryStore {
    /// What a plugin's lookup for `patron` may show.
    ///
    /// # Returns
    ///
    /// `None` when nothing is hidden: a lookup for nobody, or for a patron
    /// who sees the whole library.
    ///
    /// # Errors
    ///
    /// `not_found` for a patron the library does not have, `forbidden` for a
    /// disabled one, and `unavailable` when the library cannot be read.
    pub async fn plugin_view(&self, patron: Option<i64>) -> Answer<Option<WorkScope>> {
        let Some(patron) = patron else {
            return Ok(None);
        };
        let user = self.plugin_patron(patron).await?;
        crate::config_documents::work_scope_for_user(self, &user)
            .await
            .map_err(refusal)
    }

    /// The book a plugin names, when `scope` lets it be seen. An episode is
    /// answered as it is, not as its podcast.
    ///
    /// # Arguments
    ///
    /// * `name` - How the plugin names it.
    /// * `caller_key` - The plugin's key: whose product ids it means when it
    ///   does not say.
    /// * `scope` - From [`Self::plugin_view`].
    ///
    /// # Errors
    ///
    /// `not_found` for a book the library does not know or `scope` hides,
    /// and `unavailable` when the library cannot be read.
    pub async fn plugin_book(
        &self,
        name: BookName<'_>,
        caller_key: &str,
        scope: Option<&WorkScope>,
    ) -> Answer<FoundBook> {
        let found = self
            .find_book(name, caller_key)
            .await
            .map_err(refusal)?
            .ok_or_else(unknown_book)?;
        if self
            .work_visible_in(&found.work_id, scope)
            .await
            .map_err(refusal)?
        {
            Ok(found)
        } else {
            Err(unknown_book())
        }
    }

    /// One page of the library's books, by title.
    ///
    /// # Arguments
    ///
    /// * `page` - The checked cursor and limit.
    /// * `scope` - From [`Self::plugin_view`].
    ///
    /// # Errors
    ///
    /// `invalid_cursor` for a cursor this did not answer, and `unavailable`
    /// when the library cannot be read.
    pub async fn plugin_books(
        &self,
        page: CheckedPage<'_>,
        scope: Option<WorkScope>,
    ) -> Answer<BookPage> {
        let after = match page.cursor {
            Some(cursor) => Some(self.title_cursor(cursor).await?),
            None => None,
        };
        let page = self
            .library_works_page(&WorkPageQuery {
                sort: WorkSort::Title,
                scope,
                after,
                limit: page.limit.into(),
                ..WorkPageQuery::default()
            })
            .await
            .map_err(refusal)?;
        Ok(BookPage {
            cursor: page.next.map(|next| {
                let cursor = next.encode();
                if cursor_fits(&cursor) {
                    cursor
                } else {
                    format!("{ROW_CURSOR}{}", next.work_id)
                }
            }),
            books: page.works.into_iter().map(book_summary).collect(),
        })
    }

    /// Reads a cursor of [`Self::plugin_books`].
    async fn title_cursor(&self, cursor: &str) -> Answer<WorkCursor> {
        let invalid = || PluginError::invalid_cursor("unknown cursor");
        let Some(work_id) = cursor.strip_prefix(ROW_CURSOR) else {
            return WorkCursor::decode(cursor)
                .ok()
                .filter(|cursor| cursor.sort == WorkSort::Title)
                .ok_or_else(invalid);
        };
        let row = library_work_rows::Entity::find_by_id(work_id.to_owned())
            .one(self.db())
            .await
            .map_err(|err| refusal(LibraryError::Orm(err)))?
            .ok_or_else(invalid)?;
        Ok(WorkCursor {
            sort: WorkSort::Title,
            key: row.sort_title,
            title: None,
            work_id: row.work_id,
        })
    }

    /// One book in full. An episode is answered with its podcast.
    ///
    /// # Arguments
    ///
    /// As [`Self::plugin_book`].
    ///
    /// # Errors
    ///
    /// As [`Self::plugin_book`].
    pub async fn plugin_book_detail(
        &self,
        name: BookName<'_>,
        caller_key: &str,
        scope: Option<&WorkScope>,
    ) -> Answer<LibraryBook> {
        let found = self.plugin_book(name, caller_key, scope).await?;
        let work_id = self
            .podcast_of(&found.work_id)
            .await
            .map_err(refusal)?
            .unwrap_or_else(|| found.work_id.clone());
        // Naming an episode shows no more of its podcast than naming that.
        if work_id != found.work_id
            && !self
                .work_visible_in(&work_id, scope)
                .await
                .map_err(refusal)?
        {
            return Err(unknown_book());
        }
        self.book_detail(&work_id, scope)
            .await
            .map_err(refusal)?
            .ok_or_else(unknown_book)
    }

    /// Everything a plugin learns of a work, without the names `scope` hides.
    async fn book_detail(
        &self,
        work_id: &str,
        scope: Option<&WorkScope>,
    ) -> Result<Option<LibraryBook>> {
        let Some(work) = self.library_work_detail(work_id).await? else {
            return Ok(None);
        };
        let names = self.names_of_work(&work, scope).await?;
        let held = !self
            .held_works_among(&[work_id.to_owned()], None)
            .await?
            .is_empty();
        Ok(Some(LibraryBook {
            work_id: work.id,
            kind: work_kind(work.kind),
            title: work.title,
            description: work
                .description
                .as_deref()
                .map(plain_text)
                .filter(|text| !text.is_empty()),
            series_position: work.series_position,
            genres: work.genres.into_iter().map(|genre| genre.label).collect(),
            names,
            editions: work.editions.into_iter().map(library_edition).collect(),
            held,
            library_url: None,
        }))
    }

    /// The series, authors and narrators of a work, in that order: the
    /// series its position is in first, and authors as they are billed.
    /// Without those `scope` hides by name.
    async fn names_of_work(
        &self,
        work: &WorkDetail,
        scope: Option<&WorkScope>,
    ) -> Result<Vec<LibraryName>> {
        let one = [work.id.clone()];
        let mut names = Vec::new();
        let mut series = self.series_of_works(&one, None).await?;
        series.sort_by_key(|entry| Some(&entry.entity.name) != work.series.as_ref());
        let mut authors = self.people_of_works(&one, PersonRole::Author).await?;
        authors.sort_by_key(|entry| {
            work.authors
                .iter()
                .position(|author| *author == entry.entity.name)
                .unwrap_or(usize::MAX)
        });
        let narrators = self.people_of_works(&one, PersonRole::Narrator).await?;
        for (kind, entries) in [
            (LibraryNameKind::Series, series),
            (LibraryNameKind::Author, authors),
            (LibraryNameKind::Narrator, narrators),
        ] {
            names.extend(entries.into_iter().map(|entry| LibraryName {
                kind,
                id: entry.entity.id,
                name: entry.entity.name,
            }));
        }
        names.retain(|name| !hides_name(scope, name.kind, &name.name));
        Ok(names)
    }

    /// One page of the series, authors or narrators of the library's books,
    /// by name.
    ///
    /// Those `scope` hides by name are left out, so a page can hold fewer
    /// than its limit, or none, and still name a next one.
    ///
    /// # Arguments
    ///
    /// * `kind` - Which.
    /// * `page` - The checked cursor and limit.
    /// * `scope` - From [`Self::plugin_view`].
    ///
    /// # Errors
    ///
    /// As [`Self::plugin_books`].
    pub async fn plugin_names(
        &self,
        kind: LibraryNameKind,
        page: CheckedPage<'_>,
        scope: Option<&WorkScope>,
    ) -> Answer<NamePage> {
        let after = page
            .cursor
            .map(EntityBrowseCursor::decode)
            .transpose()
            .map_err(|_| PluginError::invalid_cursor("unknown cursor"))?;
        let browse = match kind {
            LibraryNameKind::Series => BrowseKind::Series,
            LibraryNameKind::Author => BrowseKind::Person(PersonRole::Author),
            LibraryNameKind::Narrator => BrowseKind::Person(PersonRole::Narrator),
        };
        let page = self
            .library_entities_page(browse, after.as_ref(), page.limit.into(), scope, None)
            .await
            .map_err(|err| match err {
                // The row a cursor names by its id alone is gone.
                LibraryError::Invalid(_) => PluginError::invalid_cursor("unknown cursor"),
                err => refusal(err),
            })?;
        Ok(NamePage {
            names: page
                .rows
                .into_iter()
                .filter(|row| !hides_name(scope, kind, &row.entity.name))
                .map(|row| LibraryName {
                    kind,
                    id: row.entity.id,
                    name: row.entity.name,
                })
                .collect(),
            cursor: page.next.map(|next| {
                let cursor = next.encode();
                if cursor_fits(&cursor) {
                    return cursor;
                }
                EntityBrowseCursor {
                    name_key: None,
                    id: next.id,
                }
                .encode()
            }),
        })
    }

    /// The title and the work of each edition there is.
    async fn edition_names(
        &self,
        ids: BTreeSet<String>,
    ) -> Result<HashMap<String, (String, Option<String>)>> {
        let ids: Vec<String> = ids.into_iter().collect();
        let mut works = self
            .works_of_editions(ids.iter().cloned().collect())
            .await?;
        Ok(find_chunked::<editions::Entity, _>(self, &ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|edition| {
            let work = works.remove(&edition.id);
            (edition.id, (edition.title, work))
        })
        .collect())
    }

    /// One page of downloads, by edition.
    ///
    /// # Arguments
    ///
    /// * `state` - Which states.
    /// * `work_id` - Only the editions of this book.
    /// * `page` - The checked cursor and limit.
    ///
    /// # Errors
    ///
    /// As [`Self::plugin_books`].
    pub async fn plugin_downloads(
        &self,
        state: DownloadFilter,
        work_id: Option<&str>,
        page: CheckedPage<'_>,
    ) -> Answer<DownloadPage> {
        let from = Position::parse(page.cursor, 1)?;
        self.downloads_from(state, work_id, &from, page.limit)
            .await
            .map_err(refusal)
    }

    /// [`Self::plugin_downloads`] from a position.
    async fn downloads_from(
        &self,
        state: DownloadFilter,
        work_id: Option<&str>,
        from: &Position,
        limit: u32,
    ) -> Result<DownloadPage> {
        use edition_acquisitions::Column as C;
        let mut select =
            edition_acquisitions::Entity::find().filter(C::Status.is_in(stored_states(state)));
        if let Some(work_id) = work_id {
            select = select.filter(C::EditionId.in_subquery(editions_of(work_id)));
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::EditionId],
                    ties: Vec::new(),
                },
                from,
                limit,
                |row| [row.edition_id.clone()],
            )
            .await?;
        let mut names = self
            .edition_names(rows.iter().map(|row| row.edition_id.clone()).collect())
            .await?;
        let downloads = rows
            .into_iter()
            .filter_map(|row| {
                let (title, work_id) = names.remove(&row.edition_id)?;
                Some(DownloadEntry {
                    work_id,
                    title,
                    state: download_state(&row.status)?,
                    changed_at_unix_ms: unix_ms(&row.updated_at),
                    edition_id: row.edition_id,
                })
            })
            .collect();
        Ok(DownloadPage { downloads, cursor })
    }

    /// One page of who holds the library's books.
    ///
    /// Holdings are ordered by the store's listing and when they were
    /// added, which says nothing about whose they are.
    ///
    /// # Arguments
    ///
    /// * `query` - The checked lookup.
    /// * `identity` - Whether the plugin may learn who holds what.
    ///
    /// # Errors
    ///
    /// `forbidden` for a lookup of one patron without `identity`, and as
    /// [`Self::plugin_books`].
    pub async fn plugin_holdings(
        &self,
        query: &CheckedHoldingQuery<'_>,
        identity: bool,
    ) -> Answer<HoldingPage> {
        if query.patron.is_some() && !identity {
            return Err(PluginError::forbidden(
                "looking up one patron needs the scope that says who",
            ));
        }
        let from = Position::parse(query.page.cursor, 3)?;
        self.holdings_from(query, &from, identity)
            .await
            .map_err(refusal)
    }

    /// [`Self::plugin_holdings`] from a position.
    async fn holdings_from(
        &self,
        query: &CheckedHoldingQuery<'_>,
        from: &Position,
        identity: bool,
    ) -> Result<HoldingPage> {
        use holdings::Column as C;
        let mut select = super::holdings::find_holdings();
        if let Some(work_id) = query.work_id {
            select = select.filter(
                C::ListingId.in_subquery(
                    Query::select()
                        .column(store_listings::Column::Id)
                        .from(store_listings::Entity)
                        .and_where(
                            store_listings::Column::EditionId.in_subquery(editions_of(work_id)),
                        )
                        .to_owned(),
                ),
            );
        }
        if let Some(patron) = query.patron {
            let through_accounts = Query::select()
                .column((holdings::Entity, C::Id))
                .from(holdings::Entity)
                .inner_join(
                    account_links::Entity,
                    Condition::all()
                        .add(
                            Expr::col((account_links::Entity, account_links::Column::PluginKey))
                                .equals((holdings::Entity, C::PluginKey)),
                        )
                        .add(
                            Expr::col((account_links::Entity, account_links::Column::AccountId))
                                .equals((holdings::Entity, C::AccountId)),
                        ),
                )
                .inner_join(
                    portal_identities::Entity,
                    Expr::col((portal_identities::Entity, portal_identities::Column::Id))
                        .equals((account_links::Entity, account_links::Column::IdentityId)),
                )
                .and_where(
                    Expr::col((portal_identities::Entity, portal_identities::Column::UserId))
                        .eq(patron),
                )
                .to_owned();
            select = select.filter(
                sea_orm::Condition::any()
                    .add(C::UserId.eq(patron))
                    .add(C::Id.in_subquery(through_accounts)),
            );
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    // A holding's id is random, so the cursor still says
                    // nothing about whose it is.
                    keys: [C::ListingId, C::CreatedAt, C::Id],
                    ties: Vec::new(),
                },
                from,
                query.page.limit,
                |row| {
                    [
                        row.listing_id.clone(),
                        row.created_at.clone(),
                        row.id.clone(),
                    ]
                },
            )
            .await?;
        let listing_ids: Vec<String> = rows
            .iter()
            .map(|row| row.listing_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let listings: HashMap<String, store_listings::Model> =
            find_chunked::<store_listings::Entity, _>(self, &listing_ids, |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|listing| (listing.id.clone(), listing))
            .collect();
        let works = self
            .works_of_editions(
                listings
                    .values()
                    .map(|listing| listing.edition_id.clone())
                    .collect(),
            )
            .await?;
        let owners = if identity {
            self.owners_of_accounts(&rows).await?
        } else {
            HashMap::new()
        };
        let holdings = rows
            .into_iter()
            .filter_map(|row| {
                let listing = listings.get(&row.listing_id)?;
                // An upload or a branch's copy has no store account behind it.
                let downloadable =
                    row.account_id.is_some() && row.access != HoldingAccess::Ended.as_str();
                let owner = match (row.user_id, row.plugin_key, row.account_id) {
                    (Some(user), _, _) => Some(user),
                    (None, Some(plugin), Some(account)) => owners.get(&(plugin, account)).copied(),
                    _ => None,
                };
                Some(HoldingEntry {
                    patron_id: owner.filter(|_| identity).map(|id| id.to_string()),
                    work_id: works.get(&listing.edition_id).cloned(),
                    edition_id: listing.edition_id.clone(),
                    plugin_key: listing.plugin_key.clone(),
                    downloadable,
                    added_at_unix_ms: unix_ms(&row.created_at),
                })
            })
            .collect();
        Ok(HoldingPage { holdings, cursor })
    }

    /// The patron each store account among `rows` is linked to.
    async fn owners_of_accounts(
        &self,
        rows: &[holdings::Model],
    ) -> Result<HashMap<(String, String), i64>> {
        let accounts: Vec<String> = rows
            .iter()
            .filter_map(|row| row.account_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let links = find_chunked::<account_links::Entity, _>(self, &accounts, |part| {
            account_links::Entity::find()
                .filter(account_links::Column::AccountId.is_in(part.iter().cloned()))
        })
        .await?;
        let users = self
            .users_of_identities(links.iter().map(|link| link.identity_id).collect())
            .await?;
        Ok(links
            .into_iter()
            .filter_map(|link| {
                let user = *users.get(&link.identity_id)?;
                Some(((link.plugin_key, link.account_id), user))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blurb_loses_its_markup_and_keeps_its_lines() {
        for (blurb, text) in [
            (
                "<p>One &amp; <b>two</b></p><p>Three</p>",
                "One & two\nThree",
            ),
            ("a < b and b > a", "a < b and b > a"),
            ("Tom &amp;lt; Jerry<br/>end", "Tom &lt; Jerry\nend"),
            ("<!-- note -->plain", "plain"),
            ("cut <b", "cut <b"),
            ("<i>one</i> <b <b", "one <b <b"),
            ("<p> </p>", ""),
        ] {
            assert_eq!(plain_text(blurb), text, "{blurb}");
        }
    }

    #[test]
    fn only_a_plain_https_cover_is_passed_on() {
        let long = format!(
            "https://covers.example/{}",
            "a".repeat(MAX_PUBLIC_URL_BYTES)
        );
        for (url, passed) in [
            ("https://covers.example/1.jpg?size=500", true),
            ("https://covers.example/@home/1.jpg", true),
            ("http://covers.example/1.jpg", false),
            ("https://ann:secret@covers.example/1.jpg", false),
            ("https:///1.jpg", false),
            ("https://", false),
            ("data:image/png;base64,AAAA", false),
            (long.as_str(), false),
        ] {
            assert_eq!(public_cover(url.to_owned()).is_some(), passed, "{url}");
        }
    }

    #[test]
    fn every_filter_lets_through_the_state_it_names() {
        for (filter, state) in [
            (DownloadFilter::Queued, DownloadState::Queued),
            (DownloadFilter::Downloading, DownloadState::Downloading),
            (DownloadFilter::Acquired, DownloadState::Acquired),
            (DownloadFilter::Failed, DownloadState::Failed),
        ] {
            let stored = stored_states(filter);
            let read: Vec<_> = stored.iter().filter_map(|s| download_state(s)).collect();
            assert_eq!(read, [state]);
        }
        assert_eq!(stored_states(DownloadFilter::All).len(), 4);
        assert_eq!(download_state(AcquireStatus::NotAcquired.as_str()), None);
        assert_eq!(download_state("lost"), None);
    }
}
