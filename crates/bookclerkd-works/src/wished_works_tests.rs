use super::*;
use bookclerk_library::RecordingTrack;

/// The track of an English, unabridged recording of `kind`.
fn track(kind: &str) -> RecordingTrack {
    RecordingTrack::of_expression(kind, "unabridged", Some("en")).unwrap()
}

/// A held audiobook in `kind`, its download at `acquire_status`.
fn held(id: &str, kind: &str, acquire_status: AcquireStatus, played: bool) -> HeldEdition {
    HeldEdition {
        edition_id: id.into(),
        track: Some(track(kind)),
        is_audio: true,
        acquire_status,
        played,
    }
}

/// A begun work, with or without a position here.
fn heard(played_here: bool) -> WorkListening {
    WorkListening {
        is_started: true,
        played_here,
        ..WorkListening::default()
    }
}

#[test]
fn a_downloaded_narration_does_not_make_a_wished_dramatisation_playable() {
    let wanted = track("dramatisation");
    let read = held("read", "narration", AcquireStatus::Acquired, true);
    assert_eq!(
        arrival(
            Some(&wanted),
            std::slice::from_ref(&read),
            Some(&heard(true))
        ),
        None
    );

    // Bought, not downloaded; the narration's state and place say nothing.
    let bought = held("cast", "dramatisation", AcquireStatus::NotAcquired, false);
    let editions = [read.clone(), bought];
    let at = arrival(Some(&wanted), &editions, Some(&heard(true))).unwrap();
    assert_eq!(at.acquire_status, AcquireStatus::NotAcquired);
    assert_eq!(at.play_edition_id, None);
    assert!(!at.is_started);

    let stored = held("cast", "dramatisation", AcquireStatus::Acquired, false);
    let editions = [read, stored];
    let at = arrival(Some(&wanted), &editions, Some(&heard(true))).unwrap();
    assert_eq!(at.play_edition_id.as_deref(), Some("cast"));
    assert!(!at.is_started, "the listener heard the narration only");
    // A wish naming no recording takes either.
    let any = arrival(None, &editions, None).unwrap();
    assert_eq!(any.play_edition_id.as_deref(), Some("read"));
    assert!(any.is_started);
}

#[test]
fn another_players_report_counts_when_only_the_wished_recording_is_held() {
    let editions = [held(
        "cast",
        "dramatisation",
        AcquireStatus::Acquired,
        false,
    )];
    let wanted = track("dramatisation");
    // Played here, but not in this edition: another one, since removed.
    assert!(
        !arrival(Some(&wanted), &editions, Some(&heard(true)))
            .unwrap()
            .is_started
    );
    assert!(
        arrival(Some(&wanted), &editions, Some(&heard(false)))
            .unwrap()
            .is_started
    );
    assert!(!arrival(Some(&wanted), &editions, None).unwrap().is_started);
}

#[test]
fn a_stored_ebook_has_arrived_and_cannot_be_played() {
    let ebook = HeldEdition {
        is_audio: false,
        ..held("text", "narration", AcquireStatus::Acquired, false)
    };
    let at = arrival(None, &[ebook], None).unwrap();
    assert_eq!(at.acquire_status, AcquireStatus::Acquired);
    assert_eq!(at.play_edition_id, None);
}
