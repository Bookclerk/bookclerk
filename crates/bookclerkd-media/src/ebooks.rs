//! An ebook of an edition, written from its transcript.
//!
//! `GET /api/library/editions/{id}/ebook` answers an EPUB of the copy the
//! caller would play: the chapters the audiobook plays, each holding what
//! is said in it. The book is made when it is asked for and kept nowhere;
//! [`bookclerk_transcript::ebook`] holds the rules.
//!
//! A book's text leaves the library with this file as its audio does with
//! a saved one, so the route asks for both of what that takes: the caller
//! may play the edition here, and the Download member control is on for
//! them. Only a copy whose every file was transcribed whole has an ebook.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bookclerk_control_plane::{user_may, MemberControl};
use bookclerk_library::FileTranscript;
use bookclerk_transcript::ebook::{self, Book, Chapter};
use bookclerk_transcript::file::Transcript;
use bookclerk_transcript::plan::Mode;

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::read_failed;
use crate::node_api::uploads::owner_destinations;
use crate::playback::{
    edition_in_scope, language_param, listener, played_here, refuse, ManifestQuery, PlaybackError,
};

/// The media type of an EPUB file.
const EPUB: HeaderValue = HeaderValue::from_static("application/epub+zip");

/// The entity tag of an ebook: a digest of everything it is written
/// from but the text, and of `write_id`, which names the text. The book
/// changes when the transcript is made again, its chapters or names are
/// edited, or the rules are.
fn etag(write_id: &str, book: &Book<'_>, chapters: &[Chapter]) -> Option<HeaderValue> {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    let mut part = |text: &str| {
        hasher.update(u64::try_from(text.len()).unwrap_or(u64::MAX).to_be_bytes());
        hasher.update(text.as_bytes());
    };
    part(write_id);
    part(&ebook::FORMAT.to_string());
    part(book.identifier);
    part(book.title);
    part(book.language.unwrap_or(""));
    part(book.modified);
    part(&book.authors.len().to_string());
    for author in book.authors {
        part(author);
    }
    for chapter in chapters {
        part(&chapter.title);
        part(&chapter.start_ms.to_string());
    }
    let digest = hex::encode(hasher.finalize());
    HeaderValue::from_str(&format!("\"{}\"", digest.get(..32)?)).ok()
}

/// The name a browser saves the ebook of `title` under: the title's
/// letters and digits, with everything else as `_`.
fn file_name(title: &str) -> String {
    let safe: String = title
        .chars()
        .take(120)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim();
    if safe.is_empty() {
        "book.epub".to_owned()
    } else {
        format!("{safe}.epub")
    }
}

/// `computed_at` (RFC 3339) as the time form an EPUB states; empty when
/// it is no time.
fn modified(computed_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(computed_at)
        .map(|at| {
            at.with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string()
        })
        .unwrap_or_default()
}

/// The edition as an EPUB made from its transcript.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/ebook",
    params(
        ("id" = String, Path, description = "Edition id (an `id` in a work's `editions`)."),
        ManifestQuery,
        ("If-None-Match" = Option<String>, Header, description = "The `ETag` of an ebook the caller already holds."),
    ),
    responses(
        (status = 200, description = "The ebook: an EPUB 3 file of the chapters the edition plays, with `Content-Disposition: attachment`.", content((crate::openapi::BinaryBody = "application/epub+zip"))),
        (status = 304, description = "The ebook the caller holds is current."),
        (status = 400, description = "The language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "language must be 2 or 3 lowercase letters"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user, or the Download member control is off for the caller (`downloads_off`).", body = ErrorMessage, example = json!({"error": "downloads_off"})),
        (status = 404, description = "No such edition, or it has no ebook (`no_ebook`): the caller may not play it here, a file of the copy was not transcribed whole, or the language asked for is not the one transcribed.", body = ErrorMessage, example = json!({"error": "no_ebook"})),
        (status = 500, description = "The library could not be read, or the ebook could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "Storage is unavailable, or a transcript file could not be read; retry (`unavailable`).", body = ErrorMessage, example = json!({"error": "unavailable"})),
    ),
)]
pub(crate) async fn get_edition_ebook(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ManifestQuery>,
) -> Result<Response, PlaybackError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/ebook";
    let asked = language_param(query.language)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    if !user_may(&library, user_id, MemberControl::Download)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
    {
        return Err(refuse(StatusCode::FORBIDDEN, "downloads_off"));
    }
    let none = || refuse(StatusCode::NOT_FOUND, "no_ebook");
    let unavailable = || refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    let here = played_here(&state, &library, user_id, &edition, asked.as_deref(), ROUTE).await?;
    let (destination_id, keys) = here.copy.as_ref().ok_or_else(none)?;
    let rows = library
        .edition_transcript(&edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    // Each file of the copy in play order with its transcript, which is
    // of the file's default stream: a copy that plays another has none.
    let files: Vec<&FileTranscript> = keys
        .iter()
        .enumerate()
        .map(|(index, key)| {
            rows.iter().find(|row| {
                row.destination == *destination_id
                    && row.storage_key == *key
                    && row.readable
                    && row.mode == Mode::Full
                    && here
                        .languages
                        .stream_for(index, here.language.as_deref())
                        .is_none_or(|stream| stream.is_default)
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(none)?;
    let first = files.first().ok_or_else(none)?;
    let chapters: Vec<Chapter> = here
        .chapters
        .iter()
        .map(|chapter| Chapter {
            title: chapter.title.clone(),
            start_ms: chapter.start_ms,
        })
        .collect();
    let authors = library
        .edition_authors(&edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let identifier = match uuid::Uuid::parse_str(&edition.edition_id) {
        Ok(id) => format!("urn:uuid:{id}"),
        Err(_) => format!("urn:bookclerk:edition:{}", edition.edition_id),
    };
    let modified = modified(&first.computed_at);
    // The language that plays, else the edition's own. What the model
    // heard is added below, once the text is fetched: the tag does not
    // need it, since the transcript's write names it.
    let book = Book {
        identifier: &identifier,
        title: &edition.title,
        authors: &authors,
        language: here.language.as_deref().or(edition.language.as_deref()),
        modified: &modified,
    };
    let tag = etag(&first.write_id, &book, &chapters);
    let cache = |response: &mut Response| {
        let headers = response.headers_mut();
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        if let Some(tag) = &tag {
            headers.insert(header::ETAG, tag.clone());
        }
    };
    if tag
        .as_ref()
        .is_some_and(|tag| crate::captions::has_current(&headers, tag))
    {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        cache(&mut response);
        return Ok(response);
    }
    let destination = owner_destinations(&state)
        .await
        .map_err(|err| {
            tracing::warn!(edition_id = %edition.edition_id, error = %err, "no output destination to read a transcript from");
            unavailable()
        })?
        .into_iter()
        .find(|destination| destination.id == *destination_id)
        .ok_or_else(unavailable)?;
    let mut heard = Vec::with_capacity(files.len());
    for row in &files {
        // A file nothing is said in has a row and no transcript file.
        let Some(key) = row.transcript_key.as_deref() else {
            continue;
        };
        let bytes = destination.backend.get(key).await.map_err(|err| {
            tracing::warn!(edition_id = %edition.edition_id, key, error = %err, "could not fetch a transcript file");
            unavailable()
        })?;
        let transcript = Transcript::parse(&bytes).map_err(|err| {
            tracing::warn!(edition_id = %edition.edition_id, key, error = %err, "a stored transcript file could not be read");
            unavailable()
        })?;
        heard.push((row.offset_ms, transcript));
    }
    let sections = ebook::sections(&heard, &chapters, &edition.title);
    let book = Book {
        language: book.language.or(heard
            .iter()
            .find_map(|(_, transcript)| transcript.header.language.as_deref())),
        ..book
    };
    let bytes = ebook::to_epub(&book, &sections).map_err(|err| {
        tracing::warn!(edition_id = %edition.edition_id, error = %err, "could not write an ebook");
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the ebook could not be written",
        )
    })?;
    let mut response = ([(header::CONTENT_TYPE, EPUB)], bytes).into_response();
    cache(&mut response);
    if let Ok(value) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        file_name(&edition.title)
    )) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_ebook_is_named_for_its_title() {
        assert_eq!(file_name("Emma"), "Emma.epub");
        assert_eq!(
            file_name("  Fish & \"Chips\": a/b\\c "),
            "Fish _ _Chips__ a_b_c.epub"
        );
        assert_eq!(file_name("Émile"), "_mile.epub");
        assert_eq!(file_name(""), "book.epub");
        assert_eq!(file_name("   "), "book.epub");
        assert_eq!(file_name(&"a".repeat(500)).len(), 125);
    }

    #[test]
    fn the_time_a_transcript_was_made_is_stated_in_utc() {
        assert_eq!(
            modified("2026-12-28T11:25:07.123+01:00"),
            "2026-12-28T10:25:07Z"
        );
        assert_eq!(modified("yesterday"), "");
    }

    #[test]
    fn an_ebook_is_tagged_by_what_it_is_written_from() {
        let authors = vec!["Ann".to_owned()];
        let chapters = vec![Chapter {
            title: "One".into(),
            start_ms: 0,
        }];
        let book = Book {
            identifier: "urn:x:1",
            title: "First",
            authors: &authors,
            language: Some("en"),
            modified: "2026-12-28T10:00:00Z",
        };
        let tag = |write: &str, book: &Book<'_>, chapters: &[Chapter]| {
            etag(write, book, chapters)
                .and_then(|tag| tag.to_str().map(str::to_owned).ok())
                .expect("a tag")
        };
        let first = tag("w1", &book, &chapters);
        assert_eq!(first.len(), 34, "{first}");
        assert_eq!(first, tag("w1", &book, &chapters));
        assert_ne!(first, tag("w2", &book, &chapters));
        assert_ne!(first, tag("w1", &book, &[]));
        let renamed = Book {
            title: "Second",
            ..book.clone()
        };
        assert_ne!(first, tag("w1", &renamed, &chapters));
        let unsigned = Book {
            authors: &[],
            ..book.clone()
        };
        assert_ne!(first, tag("w1", &unsigned, &chapters));
        let moved = vec![Chapter {
            title: "One".into(),
            start_ms: 1,
        }];
        assert_ne!(first, tag("w1", &book, &moved));
    }
}
