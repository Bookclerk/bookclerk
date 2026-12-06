//! Unit tests for one-click unsubscribe tokens.

use super::*;
use crate::master_key::MasterKey;

/// A scope every test can mint for.
fn scope() -> UnsubscribeScope {
    UnsubscribeScope {
        patron: 42,
        destination_id: uuid::Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef),
        notification_type: "echo:book_new".into(),
    }
}

/// A key derived from a fresh random master key, so no test key is a
/// constant.
fn key() -> UnsubscribeKey {
    UnsubscribeKey::from_master(&MasterKey::from_test_bytes(rand::random()))
}

#[test]
fn a_minted_token_opens_to_its_scope_and_issue_time() {
    let k = key();
    let token = mint(&k, &scope(), 1_700_000_000).expect("token");
    assert!(token.len() <= MAX_TOKEN_CHARS);
    assert!(token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    let opened = open(&k, &token).expect("opens");
    assert_eq!(opened.scope, scope());
    assert_eq!(opened.issued_at, 1_700_000_000);
}

#[test]
fn another_key_or_a_changed_byte_never_opens() {
    let k = key();
    let token = mint(&k, &scope(), 7).expect("token");
    assert_eq!(open(&key(), &token), None);
    let mut bytes = ENGINE.decode(&token).unwrap();
    for i in 0..bytes.len() {
        bytes[i] ^= 1;
        assert_eq!(open(&k, &ENGINE.encode(&bytes)), None, "byte {i}");
        bytes[i] ^= 1;
    }
    // A shortened tag, padding and an empty token are refused too.
    assert_eq!(open(&k, &token[..token.len() - 2]), None);
    assert_eq!(open(&k, &format!("{token}=")), None);
    assert_eq!(open(&k, ""), None);
    assert_eq!(open(&k, &"A".repeat(MAX_TOKEN_CHARS + 4)), None);
}

#[test]
fn only_tokenable_scopes_get_a_token() {
    let k = key();
    let mut bad = scope();
    bad.patron = 0;
    assert_eq!(mint(&k, &bad, 1), None);
    let mut bad = scope();
    bad.notification_type = "Not A Type".into();
    assert_eq!(mint(&k, &bad, 1), None);
    let mut long = scope();
    long.notification_type = format!("{}:{}", "p".repeat(32), "t".repeat(64));
    assert_eq!(long.notification_type.len(), MAX_TYPE_BYTES);
    let token = mint(&k, &long, 1).expect("longest type");
    assert!(token.len() <= MAX_TOKEN_CHARS);
    assert_eq!(open(&k, &token).map(|o| o.scope), Some(long));
}

#[test]
fn a_correctly_signed_token_of_another_version_is_refused() {
    let k = key();
    let mut body = vec![TOKEN_VERSION + 1];
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&42i64.to_be_bytes());
    body.extend_from_slice(scope().destination_id.as_bytes());
    body.extend_from_slice(b"book_new");
    let mut mac = k.mac();
    mac.update(&body);
    body.extend_from_slice(&mac.finalize().into_bytes()[..MAC_BYTES]);
    assert_eq!(open(&k, &ENGINE.encode(&body)), None);
}

#[test]
fn the_key_prints_nothing_secret() {
    let k = key();
    assert_eq!(format!("{:?}", k), "UnsubscribeKey(..)");
}

#[test]
fn only_the_one_click_pair_is_a_one_click_body() {
    let form = Some("application/x-www-form-urlencoded");
    assert!(is_one_click_body(form, b"List-Unsubscribe=One-Click"));
    assert!(is_one_click_body(None, b"a=b&List-Unsubscribe=One-Click"));
    assert!(is_one_click_body(
        Some("Application/X-WWW-Form-Urlencoded; charset=utf-8"),
        b"List-Unsubscribe=One-Click"
    ));
    assert!(!is_one_click_body(form, b""));
    assert!(!is_one_click_body(form, b"List-Unsubscribe=One-Click2"));
    assert!(!is_one_click_body(form, b"list-unsubscribe=one-click"));
    assert!(!is_one_click_body(
        Some("application/json"),
        b"List-Unsubscribe=One-Click"
    ));
    let mut long = b"List-Unsubscribe=One-Click&".to_vec();
    long.resize(MAX_BODY_BYTES + 1, b'x');
    assert!(!is_one_click_body(form, &long));

    let multipart = Some("multipart/form-data; boundary=x");
    let part = b"--x\r\nContent-Disposition: form-data; name=\"List-Unsubscribe\"\r\n\r\nOne-Click\r\n--x--\r\n";
    assert!(is_one_click_body(multipart, part));
    let wrong =
        b"--x\r\nContent-Disposition: form-data; name=\"List-Unsubscribe\"\r\n\r\nNo\r\n--x--\r\n";
    assert!(!is_one_click_body(multipart, wrong));
    assert!(!is_one_click_body(multipart, b"name=\"List-Unsubscribe\""));
}

#[test]
fn a_multipart_body_is_split_on_its_boundary_and_its_field_read_whole() {
    let field = |disposition: &str, value: &str| {
        format!("--b0\r\nContent-Disposition: {disposition}\r\n\r\n{value}\r\n--b0--\r\n")
    };
    let ok =
        |content_type: &str, body: &str| is_one_click_body(Some(content_type), body.as_bytes());
    let typed = "multipart/form-data; boundary=b0";
    let named = "form-data; name=\"List-Unsubscribe\"";
    // Unquoted names and boundaries, other casing of the header and type,
    // a preamble and a second field all still read.
    assert!(ok(
        typed,
        &field("form-data; name=List-Unsubscribe", "One-Click")
    ));
    assert!(ok(
        "Multipart/Form-Data; boundary=\"b0\"",
        &format!("preamble\r\n--b0\r\ncontent-disposition:{named}\r\n\r\nOne-Click\r\n--b0--")
    ));
    assert!(ok(
        typed,
        &format!(
            "--b0\r\nContent-Disposition: form-data; name=a\r\n\r\nx\r\n\
             --b0 \r\nContent-Disposition: {named}\r\n\r\nOne-Click\r\n--b0--"
        )
    ));
    // The value is the whole value; a file or a second name is not the field.
    assert!(!ok(typed, &field(named, "One-Click-extra")));
    assert!(!ok(typed, &field(named, "One-Click\r\nmore")));
    assert!(!ok(
        typed,
        &field(named, "One-Click\r\n--b0--extra\r\nmore")
    ));
    assert!(!ok(typed, &field(named, "One-Click\r\n--b0x\r\nmore")));
    assert!(ok(
        typed,
        &format!("--b0\r\nContent-Disposition: {named}\r\n\r\nOne-Click\r\n--b0-- \t")
    ));
    assert!(!ok(
        typed,
        &field(&format!("{named}; filename=\"a\""), "One-Click")
    ));
    assert!(!ok(
        typed,
        &field(&format!("{named}; name=other"), "One-Click")
    ));
    assert!(!ok(
        typed,
        &field("attachment; name=List-Unsubscribe", "One-Click")
    ));
    assert!(!ok(
        typed,
        &field("form-data; name=\"List-Unsubscribe", "One-Click")
    ));
    // The name inside another field's value, another boundary, a missing
    // boundary or an unclosed part are not the field.
    assert!(!ok(
        typed,
        &field(
            "form-data; name=other",
            "name=\"List-Unsubscribe\"\r\n\r\nOne-Click"
        )
    ));
    assert!(!ok(
        "multipart/form-data; boundary=b1",
        &field(named, "One-Click")
    ));
    assert!(!ok("multipart/form-data", &field(named, "One-Click")));
    assert!(!ok(
        typed,
        &format!("--b0\r\nContent-Disposition: {named}\r\n\r\nOne-Click\r\n")
    ));
    assert!(!ok(
        "multipart/form-data; boundary=b",
        &field(named, "One-Click")
    ));
}
