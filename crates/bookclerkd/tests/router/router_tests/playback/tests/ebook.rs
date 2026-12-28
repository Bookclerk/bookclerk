//! The ebook of an edition through the daemon's router: what it holds,
//! who may take it, and when an edition has none.

use std::io::Read as _;

use bookclerk_library::{ChapterClaimWrite, ChapterLanguage, ChapterSource};
use bookclerk_transcript::plan::Mode;

use super::captions::{spoken, transcribed};
use super::*;

/// The text of `path` in the EPUB `bytes`.
fn page(bytes: &[u8], path: &str) -> String {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut text = String::new();
    archive
        .by_name(path)
        .expect("the file")
        .read_to_string(&mut text)
        .expect("text");
    text
}

/// A member who may play a book transcribed whole takes it as an EPUB of
/// the chapters it plays; an edition without a whole transcript has no
/// ebook, and a member whose downloads are off takes none.
#[tokio::test]
async fn a_member_takes_the_ebook_of_a_book_they_may_play() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let id = edition(
        &world,
        "B0EBOOK001",
        "First",
        "Ann Author",
        Some((KEY, &audio())),
    )
    .await;
    world
        .store
        .record_chapter_claim(
            &id,
            &ChapterClaimWrite {
                source: ChapterSource::Processed { input: None },
                list: chapters(&[("One", 0), ("Two <2>", 5_000)]),
                runtime_ms: Some(10_000),
                language: ChapterLanguage::Edition,
            },
        )
        .await
        .unwrap();
    world.store.resolve_edition_chapters(&id).await.unwrap();
    let riley = world.riley.as_str();
    let uri = format!("/api/library/editions/{id}/ebook");

    // Nothing transcribed, then only sampled: no ebook.
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "no_ebook");
    transcribed(&world, &id, KEY, &spoken(Mode::Sample)).await;
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "no_ebook");

    transcribed(&world, &id, KEY, &spoken(Mode::Full)).await;
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.headers[header::CONTENT_TYPE], "application/epub+zip");
    assert_eq!(
        answer.headers[header::CONTENT_DISPOSITION],
        "attachment; filename=\"First.epub\""
    );
    assert_eq!(answer.headers[header::CACHE_CONTROL], "private, no-cache");
    let package = page(&answer.bytes, "OEBPS/content.opf");
    assert!(package.contains(&format!(
        "<dc:identifier id=\"id\">urn:uuid:{id}</dc:identifier>"
    )));
    assert!(package.contains("<dc:title>First</dc:title>"));
    assert!(package.contains("<dc:creator>Ann Author</dc:creator>"));
    assert!(package.contains("<dc:language>en</dc:language>"));
    let nav = page(&answer.bytes, "OEBPS/nav.xhtml");
    assert!(nav.contains("<li><a href=\"section-0001.xhtml\">One</a></li>"));
    assert!(nav.contains("<li><a href=\"section-0002.xhtml\">Two &lt;2&gt;</a></li>"));
    assert!(page(&answer.bytes, "OEBPS/section-0001.xhtml")
        .contains("<h1>One</h1>\n<p>Fish &amp; &lt;chips&gt; tonight.</p>\n</body>"));
    assert!(page(&answer.bytes, "OEBPS/section-0002.xhtml")
        .contains("<h1>Two &lt;2&gt;</h1>\n<p>Again tomorrow.</p>\n</body>"));

    // The same ebook is not sent twice.
    let tag = answer.headers[header::ETAG].to_str().unwrap().to_string();
    let request = axum::http::Request::builder()
        .uri(&uri)
        .header(header::HOST, "library.test")
        .header(header::COOKIE, riley)
        .header(header::ORIGIN, "http://library.test")
        .header(header::IF_NONE_MATCH, &tag)
        .body(axum::body::Body::empty())
        .unwrap();
    let again = world.app.clone().oneshot(request).await.unwrap();
    assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(again.headers()[header::ETAG], tag.as_str());

    // A language the copy does not play, an unknown edition, a caller
    // who is not a library user.
    let answer = get(&world, &format!("{uri}?language=Spanish"), Some(riley)).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = get(
        &world,
        "/api/library/editions/no-such-edition/ebook",
        Some(riley),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&world, &uri, None).await.status, StatusCode::FORBIDDEN);

    // A transcript file that cannot be read is storage trouble.
    let stored = world.out.path().join(format!("{KEY}.transcript.jsonl"));
    let kept = std::fs::read(&stored).unwrap();
    std::fs::write(&stored, b"not a transcript").unwrap();
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.json()["error"], "unavailable");
    std::fs::remove_file(&stored).unwrap();
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    std::fs::write(&stored, kept).unwrap();

    // The book's text leaves the library as a saved file does: not for a
    // member whose downloads are off.
    let answer = send(
        &world,
        Method::PATCH,
        "/api/users/default-controls",
        None,
        Some(json!({"changes": {"download": false}})),
        None,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let answer = get(&world, &uri, Some(world.sam.as_str())).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());
    assert_eq!(answer.json()["error"], "downloads_off");
}
