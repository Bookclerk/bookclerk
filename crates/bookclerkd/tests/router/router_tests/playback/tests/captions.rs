//! Captions of a playing track through the daemon's router: who reads
//! them, when a track has them, and when the caller's copy is current.

use bookclerk_library::{FileOwner, NewCopyTranscript, NewFileTranscript};
use bookclerk_transcript::file::{self, Stretch, Transcript, Word};
use bookclerk_transcript::plan::Mode;

use super::*;

/// A transcript in `mode` of a ten-second file, with a time for each of
/// its words.
pub(super) fn spoken(mode: Mode) -> Transcript {
    let words = [
        ("Fish", 1_000, 1_300),
        ("&", 1_300, 1_500),
        ("<chips>", 1_500, 2_000),
        ("tonight.", 2_000, 2_600),
        ("Again", 6_000, 6_400),
        ("tomorrow.", 6_400, 7_000),
    ];
    Transcript {
        header: file::Header {
            transcript: file::FORMAT,
            model: "@speech/tiny".into(),
            revision: "r1".into(),
            mode,
            duration_ms: 10_000,
            language: Some("en".into()),
            word_times: true,
            covered: vec![(0, 10_000)],
        },
        stretches: vec![Stretch {
            start_ms: 1_000,
            end_ms: 7_000,
            text: "Fish & <chips> tonight. Again tomorrow.".into(),
            confidence: None,
            words: words
                .iter()
                .map(|(word, start, end)| Word((*word).into(), *start, *end))
                .collect(),
        }],
    }
}

/// Stores `transcript` beside the audio file `key` of `edition`.
pub(super) async fn transcribed(world: &World, edition: &str, key: &str, transcript: &Transcript) {
    let written_at = world
        .store
        .edition_audio_stamps(edition, "local")
        .await
        .unwrap()
        .into_iter()
        .find(|(stored, _)| stored == key)
        .expect("the audio file")
        .1;
    let transcript_key = format!("{key}.transcript.jsonl");
    std::fs::write(
        world.out.path().join(&transcript_key),
        transcript.to_bytes().unwrap(),
    )
    .unwrap();
    assert!(world
        .store
        .record_edition_file(
            "local",
            &transcript_key,
            &FileOwner::Edition(edition.to_owned()),
            FileRole::Transcript,
        )
        .await
        .unwrap());
    assert!(world
        .store
        .store_copy_transcript(&NewCopyTranscript {
            edition_id: edition,
            mode: transcript.header.mode,
            readable: true,
            model: "@speech/tiny",
            revision: "r1",
            files: &[NewFileTranscript {
                destination: "local".into(),
                storage_key: key.into(),
                written_at,
                transcript_key,
                offset_ms: 0,
                duration_ms: transcript.header.duration_ms,
                covered_ms: transcript.covered_ms(),
                words: transcript.word_count(),
            }],
        })
        .await
        .unwrap());
}

/// `GET uri` as `cookie`, holding the captions `tag` names.
async fn get_holding(world: &World, uri: &str, cookie: &str, tag: &str) -> Answer {
    let request = axum::http::Request::builder()
        .uri(uri)
        .header(header::HOST, "library.test")
        .header(header::COOKIE, cookie)
        .header(header::ORIGIN, "http://library.test")
        .header(header::IF_NONE_MATCH, tag)
        .body(axum::body::Body::empty())
        .unwrap();
    let response = world.app.clone().oneshot(request).await.unwrap();
    Answer {
        status: response.status(),
        headers: response.headers().clone(),
        bytes: response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    }
}

/// A member playing a book transcribed whole reads its captions, asks
/// again without fetching them twice, and reads none once the session is
/// over; nobody else reads them through that session.
#[tokio::test]
async fn a_listener_reads_the_captions_of_the_track_they_play() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let id = edition(
        &world,
        "B0CAPTION1",
        "First",
        "Ann Author",
        Some((KEY, &audio())),
    )
    .await;
    let riley = world.riley.as_str();

    // Before a transcript there is nothing to show, and the session says
    // so by naming no captions.
    let session = open(&world, riley, &id).await;
    assert!(session["tracks"][0].get("captions").is_none());
    let session_id = session["session_id"].as_str().unwrap().to_string();
    let path = format!("/api/playback/sessions/{session_id}/tracks/0/captions");
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "no_captions");

    // A sampled transcript is no captions either. Storing a transcript
    // changes the copy's files, so the session before it has ended.
    transcribed(&world, &id, KEY, &spoken(Mode::Sample)).await;
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.json()["error"], "session_ended");
    let session = open(&world, riley, &id).await;
    assert!(session["tracks"][0].get("captions").is_none());
    let path = format!(
        "{}/captions",
        session["tracks"][0]["path"].as_str().unwrap()
    );
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "no_captions");

    transcribed(&world, &id, KEY, &spoken(Mode::Full)).await;
    let session = open(&world, riley, &id).await;
    let session_id = session["session_id"].as_str().unwrap().to_string();
    let path = format!("/api/playback/sessions/{session_id}/tracks/0/captions");
    assert_eq!(session["tracks"][0]["captions"], path.as_str());
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.headers[header::CONTENT_TYPE],
        "text/vtt; charset=utf-8"
    );
    assert_eq!(answer.headers[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(
        String::from_utf8(answer.bytes.clone()).unwrap(),
        "WEBVTT\n\n\
         00:00:01.000 --> 00:00:02.600\nFish &amp; &lt;chips&gt; tonight.\n\n\
         00:00:06.000 --> 00:00:07.000\nAgain tomorrow.\n"
    );

    // The same captions are not sent twice; other captions are.
    let tag = answer.headers[header::ETAG].to_str().unwrap().to_string();
    for held in [tag.clone(), format!("\"other\", W/{tag}"), "*".into()] {
        let again = get_holding(&world, &path, riley, &held).await;
        assert_eq!(again.status, StatusCode::NOT_MODIFIED, "{held}");
        assert!(again.bytes.is_empty());
        assert_eq!(again.headers[header::ETAG], tag.as_str());
    }
    let other = get_holding(&world, &path, riley, "\"other\"").await;
    assert_eq!(other.status, StatusCode::OK);

    // The text of a book is for who plays it: not another member, not a
    // caller who is not signed in, and nobody once the session closed.
    let answer = get(&world, &path, Some(world.sam.as_str())).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "unknown_session");
    assert_eq!(get(&world, &path, None).await.status, StatusCode::FORBIDDEN);
    let answer = get(
        &world,
        &format!("/api/playback/sessions/{session_id}/tracks/1/captions"),
        Some(riley),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "unknown_track");

    // A transcript file that is gone, or is no transcript, is storage
    // trouble, not a book without captions.
    let stored = world.out.path().join(format!("{KEY}.transcript.jsonl"));
    std::fs::write(&stored, b"not a transcript").unwrap();
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.json()["error"], "unavailable");
    std::fs::remove_file(&stored).unwrap();
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.json()["error"], "unavailable");

    let answer = post(
        &world,
        &format!("/api/playback/sessions/{session_id}/close"),
        Some(riley),
        json!({"position_ms": 5_000, "listened_ms": 1_000}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let answer = get(&world, &path, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.json()["error"], "session_ended");
}
