//! The account holder's Audible wishlist: `listWantedTitles`, and the
//! want-to-read shelf of `readPersonalState` and `writePersonalState`
//! (`docs/adr/store-personal-state.md`, decision 13).
//!
//! Audible keeps no reading shelves. A title's reading status here says one
//! thing: whether it is on the wishlist (`wantToRead`) or not (`none`).
//! Titles are asked for by identifiers, because a wished-for title is not in
//! the account's library and so has no product id the host knows; the
//! reference this plugin answers with is the title's ASIN.

use std::collections::{HashMap, HashSet};

use audible_rs::api::client::Client;
use bookclerk_audible_catalog::personal::{
    parse_collection_state, parse_wishlist_page, wishlist_add_body, WishlistPage,
    MAX_FINISHED_CONTINUATION_BYTES, WISHLIST_ID,
};
use bookclerk_audible_catalog::{
    is_valid_asin, parse_catalog_products, CatalogList, CatalogProduct,
};
use bookclerk_plugin_abi::{
    MAX_WANTED_TITLES, MAX_WANTED_TITLE_AUTHORS, MAX_WANTED_TITLE_AUTHOR_BYTES,
    MAX_WANTED_TITLE_BYTES,
};
use bookclerk_plugin_sdk::http::Method;
use bookclerk_plugin_sdk::{
    Identifier, IdentifierScheme, ListWantedTitlesParams, PersonalStateChange, PersonalStateEntry,
    PersonalTitleRef, PersonalWriteOutcome, PersonalWriteStatus, PluginError, PluginErrorCode,
    ReadingStatus, WantedTitle, WantedTitles,
};

use crate::guest::{capturing_authenticator, client_for, internal};
use crate::personal::{credential_for, outcome, refusal, send_failure, send_for_body, Halted};

/// Most pages of the wishlist one lookup follows.
const MAX_WISHLIST_PAGES: usize = 200;

/// Most ASINs one catalog lookup names.
const MAX_CATALOG_ASINS: usize = 50;

/// Where a page of the wishlist starts: Audible's token of the page, and how
/// many of its titles earlier calls listed. Audible may put more titles on a
/// page than one reply carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Place {
    /// Audible's continuation token; `None` for the first page.
    token: Option<String>,
    /// Titles of the page already listed.
    skip: usize,
}

impl Place {
    /// The place `cursor` names; the start for an empty one.
    ///
    /// # Errors
    ///
    /// `invalid_cursor` when the host sent one this plugin never made.
    fn parse(cursor: &str) -> Result<Self, PluginError> {
        if cursor.is_empty() {
            return Ok(Self::default());
        }
        let invalid = || PluginError::invalid_cursor("not a place in the wishlist");
        let (skip, token) = cursor.split_once('.').ok_or_else(invalid)?;
        let skip = skip.parse().map_err(|_| invalid())?;
        let usable = token.len() <= MAX_FINISHED_CONTINUATION_BYTES
            && token.bytes().all(|b| b.is_ascii_graphic());
        if !usable || (skip == 0 && token.is_empty()) {
            return Err(invalid());
        }
        Ok(Self {
            token: (!token.is_empty()).then(|| token.to_owned()),
            skip,
        })
    }

    /// The cursor [`Self::parse`] reads back.
    fn cursor(&self) -> String {
        format!("{}.{}", self.skip, self.token.as_deref().unwrap_or(""))
    }
}

/// One page of the wishlist as Audible cuts it.
///
/// # Errors
///
/// A failed request, a reply that does not read, or one that names a next
/// page which cannot be asked for: a list cut short would read as titles
/// taken off it.
async fn read_page(
    client: &Client,
    marketplace: &str,
    token: Option<&str>,
) -> Result<WishlistPage, PluginError> {
    let mut request = client
        .request(Method::GET, format!("/1.0/collections/{WISHLIST_ID}/items"))
        .country_code(marketplace)
        .query("response_groups", "always-returned");
    if let Some(token) = token {
        request = request.query("continuation_token", token);
    }
    let body = send_for_body(request, "the wishlist", false)
        .await?
        .unwrap_or_default();
    let page = parse_wishlist_page(&body).map_err(|e| PluginError::internal(e.to_string()))?;
    if page.unusable_continuation {
        return Err(PluginError::internal(
            "Audible's wishlist named a next page that cannot be read",
        ));
    }
    if page.continuation.is_some() && page.continuation.as_deref() == token {
        return Err(PluginError::internal(
            "Audible's wishlist named a page already read",
        ));
    }
    Ok(page)
}

/// Every ASIN on the wishlist with when it was added (unix milliseconds, 0
/// when Audible does not say).
///
/// # Errors
///
/// As [`read_page`], and a list longer than [`MAX_WISHLIST_PAGES`].
async fn read_wishlist(
    client: &Client,
    marketplace: &str,
) -> Result<HashMap<String, u64>, PluginError> {
    let mut listed = HashMap::new();
    let mut token: Option<String> = None;
    for _ in 0..MAX_WISHLIST_PAGES {
        let page = read_page(client, marketplace, token.as_deref()).await?;
        for item in page.items {
            listed.entry(item.asin).or_insert(item.added_at_ms);
        }
        token = page.continuation;
        if token.is_none() {
            return Ok(listed);
        }
    }
    Err(PluginError::internal(format!(
        "Audible's wishlist did not end within {MAX_WISHLIST_PAGES} pages"
    )))
}

/// What Audible's catalog says of each of `asins` it sells in this
/// marketplace, by ASIN. Podcasts and series are left out.
///
/// # Errors
///
/// A failed request or a reply that does not read.
async fn read_catalog(
    client: &Client,
    marketplace: &str,
    asins: &[String],
) -> Result<HashMap<String, CatalogProduct>, PluginError> {
    let mut found = HashMap::new();
    for part in asins.chunks(MAX_CATALOG_ASINS) {
        let request = client
            .request(Method::GET, "/1.0/catalog/products")
            .country_code(marketplace)
            .query("asins", part.join(","))
            .query(
                "response_groups",
                "product_desc,product_attrs,contributors,media",
            );
        let body = send_for_body(request, "the wishlist's titles", false)
            .await?
            .unwrap_or_default();
        let products = parse_catalog_products(&body, CatalogList::Products)
            .map_err(|e| PluginError::internal(e.to_string()))?;
        // Audible echoes an ASIN it does not sell with no title.
        found.extend(
            products
                .into_iter()
                .filter(|p| p.title.as_deref().is_some_and(|t| !t.trim().is_empty()))
                .map(|p| (p.asin.to_ascii_uppercase(), p)),
        );
    }
    Ok(found)
}

/// `text` on one line, within `max` bytes; `None` when nothing is left.
fn line(text: &str, max: usize) -> Option<String> {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut kept = flat.trim();
    if kept.len() > max {
        let end = (0..=max)
            .rev()
            .find(|at| kept.is_char_boundary(*at))
            .unwrap_or(0);
        kept = kept.get(..end).unwrap_or_default().trim_end();
    }
    (!kept.is_empty()).then(|| kept.to_owned())
}

/// The listed title for `product`; `None` without a title to show.
fn wanted_title(asin: &str, marketplace: &str, product: &CatalogProduct) -> Option<WantedTitle> {
    let title = line(product.title.as_deref()?, MAX_WANTED_TITLE_BYTES)?;
    let authors = product
        .authors
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .filter_map(|name| line(name, MAX_WANTED_TITLE_AUTHOR_BYTES))
        .take(MAX_WANTED_TITLE_AUTHORS)
        .collect();
    let mut identifiers = vec![Identifier {
        scheme: IdentifierScheme::Asin,
        value: asin.to_owned(),
        marketplace: Some(marketplace.to_owned()),
    }];
    identifiers.extend(product.isbn.as_ref().map(|isbn| Identifier {
        scheme: IdentifierScheme::Isbn,
        value: isbn.clone(),
        marketplace: None,
    }));
    Some(WantedTitle {
        store_ref: asin.to_owned(),
        title,
        authors,
        identifiers,
        other_identifiers: Vec::new(),
        cover_url: product
            .cover_url
            .clone()
            .filter(|url| url.starts_with("https://") && url.len() <= MAX_WANTED_TITLE_BYTES),
    })
}

/// The titles at `place` and where the next ones start.
///
/// A title the catalog no longer describes has no name to list and is left
/// out. The host does not take that for a removal: it asks for the title's
/// shelf first ([`read_shelves`]), which still says it is wanted.
///
/// # Errors
///
/// As [`read_page`] and [`read_catalog`].
async fn list_titles(
    client: &Client,
    marketplace: &str,
    place: &Place,
) -> Result<WantedTitles, PluginError> {
    let page = read_page(client, marketplace, place.token.as_deref()).await?;
    let asins: Vec<String> = page
        .items
        .iter()
        .skip(place.skip)
        .take(MAX_WANTED_TITLES)
        .map(|item| item.asin.clone())
        .collect();
    let next = if place.skip.saturating_add(asins.len()) < page.items.len() {
        Some(Place {
            token: place.token.clone(),
            skip: place.skip + asins.len(),
        })
    } else {
        page.continuation.map(|token| Place {
            token: Some(token),
            skip: 0,
        })
    };
    let products = read_catalog(client, marketplace, &asins).await?;
    Ok(WantedTitles {
        titles: asins
            .iter()
            .filter_map(|asin| wanted_title(asin, marketplace, products.get(asin)?))
            .collect(),
        next_cursor: next.map(|place| place.cursor()).unwrap_or_default(),
        refreshed_credentials: None,
    })
}

/// `listWantedTitles`: the account holder's wishlist, a page at a time.
///
/// # Errors
///
/// `unauthorized` for a missing or foreign credential, `invalid_cursor` for
/// a cursor this plugin did not make, and the error of a failed Audible
/// request.
pub async fn guest_list_wanted_titles(
    params: &ListWantedTitlesParams,
) -> Result<WantedTitles, PluginError> {
    let place = Place::parse(&params.cursor)?;
    let creds = credential_for(&params.account_id, &params.credential)?;
    let (auth, refreshed) = capturing_authenticator(&creds).map_err(internal)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.credential.refresh_kept_elsewhere).map_err(internal)?;
    let mut titles = list_titles(&client, &marketplace, &place).await?;
    titles.refreshed_credentials = refreshed.hand_back(&creds);
    Ok(titles)
}

/// The ASINs `title` may be on Audible, best first: the reference this
/// plugin gave it, else its ASIN identifiers.
fn asins_of(title: &PersonalTitleRef) -> Vec<String> {
    let known = title.store_ref.trim().to_ascii_uppercase();
    if is_valid_asin(&known) {
        return vec![known];
    }
    title
        .identifiers
        .iter()
        .filter(|id| id.scheme == IdentifierScheme::Asin)
        .map(|id| id.value.trim().to_ascii_uppercase())
        .filter(|asin| is_valid_asin(asin))
        .fold(Vec::new(), |mut kept, asin| {
            if !kept.contains(&asin) {
                kept.push(asin);
            }
            kept
        })
}

/// Whether `title` names an ASIN this plugin could look for.
pub(crate) fn names_asin(title: &PersonalTitleRef) -> bool {
    !asins_of(title).is_empty()
}

/// Whether each of `titles` is on the wishlist: one entry per title Audible
/// has, with the ASIN as its reference. A title this marketplace does not
/// sell is left out, unless the wishlist holds it or this plugin named it
/// before.
///
/// # Errors
///
/// As [`read_wishlist`] and [`read_catalog`].
pub(crate) async fn read_shelves(
    client: &Client,
    marketplace: &str,
    titles: &[PersonalTitleRef],
) -> Result<Vec<PersonalStateEntry>, PluginError> {
    let asked: Vec<(&PersonalTitleRef, Vec<String>)> = titles
        .iter()
        .map(|title| (title, asins_of(title)))
        .filter(|(_, asins)| !asins.is_empty())
        .collect();
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let listed = read_wishlist(client, marketplace).await?;
    let unknown: Vec<String> = asked
        .iter()
        .filter(|(title, asins)| {
            title.store_ref.is_empty() && !asins.iter().any(|asin| listed.contains_key(asin))
        })
        .flat_map(|(_, asins)| asins.iter().cloned())
        .collect::<HashSet<String>>()
        .into_iter()
        .collect();
    let sold = read_catalog(client, marketplace, &unknown).await?;
    Ok(asked
        .into_iter()
        .filter_map(|(title, asins)| {
            let wanted = asins.iter().find(|asin| listed.contains_key(*asin));
            let asin = match wanted {
                Some(asin) => asin,
                None if title.store_ref.is_empty() => {
                    asins.iter().find(|asin| sold.contains_key(*asin))?
                }
                None => asins.first()?,
            };
            Some(PersonalStateEntry {
                product_id: title.product_id.clone(),
                store_ref: Some(asin.clone()),
                reading_status: if wanted.is_some() {
                    ReadingStatus::WantToRead
                } else {
                    ReadingStatus::None
                },
                reading_status_changed_at_unix_ms: wanted
                    .and_then(|asin| listed.get(asin).copied())
                    .filter(|at| *at > 0),
                ..PersonalStateEntry::default()
            })
        })
        .collect())
}

/// Whether a wishlist write puts titles on the list or takes them off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListWrite {
    /// Put them on.
    Add,
    /// Take them off.
    Remove,
}

/// The state token of the wishlist, which its next change must name.
///
/// # Errors
///
/// [`Halted`] when Audible asks to slow down or refuses the sign-in; the
/// inner outcome (for no title) on any other failure.
async fn list_state(
    client: &Client,
    marketplace: &str,
) -> Result<Result<String, PersonalWriteOutcome>, Halted> {
    let request = client
        .request(Method::GET, format!("/1.0/collections/{WISHLIST_ID}"))
        .country_code(marketplace);
    let failed = |why: &str| {
        Ok(Err(outcome(
            "",
            PersonalWriteStatus::Failed,
            Some(PluginErrorCode::Internal),
            Some(why.to_owned()),
        )))
    };
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => return send_failure("", "wishlist lookup", err).map(Err),
    };
    if !response.status().is_success() {
        return refusal(
            "",
            "the wishlist lookup",
            response.status(),
            response.headers(),
        )
        .map(Err);
    }
    let Ok(body) = response.bytes().await else {
        return failed("reading Audible's wishlist reply failed");
    };
    match parse_collection_state(&body) {
        Ok(Some(token)) => Ok(Ok(token)),
        Ok(None) | Err(_) => failed("Audible's wishlist reply named no state"),
    }
}

/// Changes the wishlist by `asins` with one request.
///
/// # Returns
///
/// The outcome, the same for every title and naming none.
///
/// # Errors
///
/// [`Halted`] when Audible asks to slow down or refuses the sign-in.
async fn change_list(
    client: &Client,
    marketplace: &str,
    write: ListWrite,
    asins: &[String],
) -> Result<PersonalWriteOutcome, Halted> {
    let state = match list_state(client, marketplace).await? {
        Ok(state) => state,
        Err(failed) => return Ok(failed),
    };
    let path = format!("/1.0/collections/{WISHLIST_ID}/items");
    let request = match write {
        ListWrite::Add => client
            .request(Method::POST, path)
            .country_code(marketplace)
            .body(wishlist_add_body(asins, &state)),
        ListWrite::Remove => asins.iter().fold(
            client
                .request(Method::DELETE, path)
                .country_code(marketplace)
                .query("state_token", &state),
            |request, asin| request.query("asins", asin),
        ),
    };
    match request.send().await {
        Ok(response) if response.status().is_success() => {
            Ok(outcome("", PersonalWriteStatus::Applied, None, None))
        }
        Ok(response) => refusal(
            "",
            "the wishlist change",
            response.status(),
            response.headers(),
        ),
        Err(err) => send_failure("", "wishlist change", err),
    }
}

/// Saves the shelf of each of `changes`: `wantToRead` puts the title on the
/// wishlist, any other shelf takes it off. All titles one way share a
/// request; when Audible refuses it, each goes in its own, so one title
/// Audible does not take keeps no other off the list.
///
/// # Arguments
///
/// * `client` - The account's client.
/// * `marketplace` - Its marketplace.
/// * `changes` - The changes that carry a reading status.
/// * `outcomes` - Takes one outcome per change.
///
/// # Errors
///
/// [`Halted`] when Audible asks to slow down or refuses the sign-in; the
/// changes answered before are in `outcomes`.
pub(crate) async fn write_shelves(
    client: &Client,
    marketplace: &str,
    changes: &[&PersonalStateChange],
    outcomes: &mut Vec<PersonalWriteOutcome>,
) -> Result<(), Halted> {
    let mut adds: Vec<(&str, String)> = Vec::new();
    let mut removes: Vec<(&str, String)> = Vec::new();
    for change in changes {
        let id = change.entry.product_id.as_str();
        let asin = change
            .entry
            .store_ref
            .as_deref()
            .filter(|r| !r.is_empty())
            .unwrap_or(id)
            .trim()
            .to_ascii_uppercase();
        if !is_valid_asin(&asin) {
            outcomes.push(outcome(
                id,
                PersonalWriteStatus::Refused,
                Some(PluginErrorCode::InvalidParams),
                Some("not an Audible ASIN".into()),
            ));
            continue;
        }
        match change.entry.reading_status {
            ReadingStatus::WantToRead => adds.push((id, asin)),
            ReadingStatus::None
            | ReadingStatus::Reading
            | ReadingStatus::Read
            | ReadingStatus::DidNotFinish => removes.push((id, asin)),
            // No shelf was named: nothing to do.
            ReadingStatus::Unknown => {
                outcomes.push(outcome(id, PersonalWriteStatus::Applied, None, None));
            }
        }
    }
    for (write, titles) in [(ListWrite::Remove, removes), (ListWrite::Add, adds)] {
        if titles.is_empty() {
            continue;
        }
        let asins: Vec<String> = titles.iter().map(|(_, asin)| asin.clone()).collect();
        let together = change_list(client, marketplace, write, &asins).await?;
        if together.status != PersonalWriteStatus::Refused || titles.len() == 1 {
            outcomes.extend(titles.iter().map(|(id, _)| PersonalWriteOutcome {
                product_id: (*id).to_owned(),
                ..together.clone()
            }));
            continue;
        }
        for (id, asin) in titles {
            let alone = change_list(client, marketplace, write, &[asin]).await?;
            outcomes.push(PersonalWriteOutcome {
                product_id: id.to_owned(),
                ..alone
            });
        }
    }
    Ok(())
}

/// Wiremock tests of the list and its changes against a stand-in Audible.
#[cfg(test)]
#[path = "wishlist_tests.rs"]
mod tests;
