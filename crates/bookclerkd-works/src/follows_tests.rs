//! Unit tests of the follow check's notification text.

/// Catalog text too long or too odd for the message rules is cut and
/// flattened, so the notification is still accepted.
#[test]
fn notification_text_fits_the_message_rules() {
    assert_eq!(super::one_line("Dune\u{200F}\nMessiah"), "Dune  Messiah");
    assert_eq!(super::clipped("short".into(), 10), "short");
    let long = "é".repeat(200);
    let cut = super::clipped(long, 256);
    assert!(cut.len() <= 256);
    assert!(cut.ends_with('…'));
    let title = format!("New from Saga: {}", "x".repeat(4096));
    let cut = super::clipped(
        title,
        super::notification_cap(super::MAX_NOTIFICATION_TITLE_BYTES),
    );
    assert_eq!(
        cut.len(),
        super::notification_cap(super::MAX_NOTIFICATION_TITLE_BYTES)
    );
}
