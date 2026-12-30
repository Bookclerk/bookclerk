//! Campaign parameters and open-image tokens.

use bookclerk_plugin_abi::{NotificationAlertAction, NotificationSeverity};
use chrono::TimeZone as _;

use super::*;
use crate::FollowKind;

/// An attribution every test can use.
fn sample() -> Attribution {
    Attribution::new("follow_new_title", "2026-w52", "series-se_1").unwrap()
}

/// A notification to patron 1 about `link_path`.
fn notice(link_path: &str) -> NewNotification {
    NewNotification {
        notification_type: FOLLOW_NEW_TITLE_NOTIFICATION_TYPE.into(),
        audience: NotificationAudience::Patron,
        severity: NotificationSeverity::Info,
        title: "New from A".into(),
        text: "B".into(),
        link_path: Some(link_path.into()),
        fields: Vec::new(),
        group_key: None,
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron: Some(1),
    }
}

#[test]
fn a_decorated_link_stays_readable_and_keeps_what_it_had() {
    let utm = "utm_source=bookclerk&utm_medium=email&utm_campaign=follow_new_title\
               &utm_id=2026-w52&utm_content=series-se_1";
    for (link, expected) in [
        (
            "https://l.example/series/se_1",
            format!("https://l.example/series/se_1?{utm}"),
        ),
        (
            "https://l.example/books/wk_1?tab=notes&q=a%20b#reviews",
            format!("https://l.example/books/wk_1?tab=notes&q=a%20b&{utm}#reviews"),
        ),
        (
            "/books/wk_1?utm_source=other&utm_term=x&utm_id=1",
            format!("/books/wk_1?utm_term=x&{utm}"),
        ),
        ("/books/wk_1?#top", format!("/books/wk_1?{utm}#top")),
    ] {
        let out = sample().decorate(link);
        assert_eq!(out, expected);
        // Decorating twice changes nothing, and it reads back.
        assert_eq!(sample().decorate(&out), out);
        let query = out.split_once('?').unwrap().1;
        let query = query.split('#').next().unwrap();
        assert_eq!(Attribution::from_query(query), Some(sample()));
    }
}

#[test]
fn a_query_that_is_not_ours_reads_as_nothing() {
    for query in [
        "",
        "q=1",
        "utm_source=bookclerk&utm_medium=email&utm_campaign=a&utm_id=b",
        "utm_source=news&utm_medium=email&utm_campaign=a&utm_id=b&utm_content=c",
        "utm_source=bookclerk&utm_medium=cpc&utm_campaign=a&utm_id=b&utm_content=c",
        "utm_source=bookclerk&utm_medium=email&utm_campaign=a%20&utm_id=b&utm_content=c",
        "utm_source=bookclerk&utm_medium=email&utm_campaign=&utm_id=b&utm_content=c",
        "utm_source=bookclerk&utm_medium=email&utm_campaign=a&utm_id=b&utm_content=c&utm_id=d",
    ] {
        assert_eq!(Attribution::from_query(query), None, "{query}");
    }
    assert!(Attribution::new(&"a".repeat(MAX_CAMPAIGN_BYTES), "b", "c").is_some());
    assert!(Attribution::new(&"a".repeat(MAX_CAMPAIGN_BYTES + 1), "b", "c").is_none());
}

#[test]
fn only_pages_about_books_and_people_are_decorated() {
    for path in [
        "/books/wk_1",
        "/books/audible/B002V0QK4C",
        "/series/se_1",
        "/people/ct_1",
    ] {
        assert!(is_attributable(path), "{path}");
    }
    for path in [
        "/",
        "/books/",
        "/books/../login",
        "/books/%2e%2e/login",
        "/books/a/../b",
        "/books/a/b/c",
        "/books/a?x=1",
        "/books/a b",
        "/login",
        "/invite/abc",
        "/recover/abc",
        "/reset/abc",
        "/unsubscribe/abc",
        "/settings",
        "/authors/ct_1",
        "//evil.example/books/a",
    ] {
        assert!(!is_attributable(path), "{path}");
    }
}

/// A follow's notice links to a page whose link may be decorated, whatever
/// is followed.
#[test]
fn every_followed_page_is_decorated() {
    let at = Utc.with_ymd_and_hms(2026, 12, 26, 9, 0, 0).unwrap();
    for (kind, placement) in FollowKind::ALL.iter().zip(["series-x_1", "person-x_1"]) {
        assert_eq!(
            attribution_of(&notice(&kind.page_path("x_1")), at),
            Attribution::new("follow_new_title", "2026-w52", placement),
            "{kind:?}"
        );
    }
}

#[test]
fn only_the_librarys_own_book_messages_are_attributed() {
    let at = Utc.with_ymd_and_hms(2026, 12, 26, 9, 0, 0).unwrap();
    assert_eq!(attribution_of(&notice("/series/se_1"), at), Some(sample()));
    // The weekly run is the ISO week, whose year is not always the date's.
    let new_year = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
    assert_eq!(weekly_run(new_year), "2026-w53");

    let new_book = |link_path: &str| NewNotification {
        notification_type: NEW_BOOKS_NOTIFICATION_TYPE.into(),
        ..notice(link_path)
    };
    assert_eq!(
        attribution_of(&new_book("/books/wk_1"), at),
        Attribution::new("new_books", "2026-w52", "book-wk_1")
    );
    // One that counts many books links to all of them.
    assert_eq!(attribution_of(&new_book("/library"), at), None);

    assert_eq!(attribution_of(&notice("/settings"), at), None);
    for change in [
        |n: &mut NewNotification| n.audience = NotificationAudience::Operational,
        |n: &mut NewNotification| n.audience = NotificationAudience::Account,
        |n: &mut NewNotification| n.source = "echo".into(),
        |n: &mut NewNotification| n.notification_type = "test".into(),
        |n: &mut NewNotification| n.link_path = None,
    ] {
        let mut other = notice("/series/se_1");
        change(&mut other);
        assert_eq!(attribution_of(&other, at), None, "{other:?}");
    }
}

#[test]
fn an_open_token_opens_only_whole_and_in_time() {
    let key = OpenImageKey::from_bytes(rand::random());
    let nonce = rand::random();
    let token = mint_open_token(&key, &sample(), nonce, 1_000).unwrap();
    assert!(token.len() <= MAX_OPEN_TOKEN_CHARS);
    let opened = open_message_token(&key, &token, 999).unwrap();
    assert_eq!(
        opened,
        OpenedImage {
            campaign: "follow_new_title".into(),
            run: "2026-w52".into(),
            nonce,
            expires_at: 1_000,
        }
    );
    assert_eq!(open_message_token(&key, &token, 1_000), None);
    let other = OpenImageKey::from_bytes(rand::random());
    assert_eq!(open_message_token(&other, &token, 0), None);
    for at in 0..token.len() {
        let mut bad = token.clone().into_bytes();
        bad[at] = if bad[at] == b'A' { b'B' } else { b'A' };
        let bad = String::from_utf8(bad).unwrap();
        assert_eq!(open_message_token(&key, &bad, 0), None, "{at}");
        assert_eq!(open_message_token(&key, &token[..at], 0), None, "{at}");
    }
    assert_eq!(format!("{key:?}"), "OpenImageKey(..)");
}

#[test]
fn taste_needs_recorded_visits() {
    let wanted = EngagementConsent {
        visits: false,
        taste: true,
        opens: true,
    };
    assert_eq!(
        wanted.effective(),
        EngagementConsent {
            opens: true,
            ..EngagementConsent::default()
        }
    );
}
