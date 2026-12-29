//! Shared oracle for the `audible_sign_in` fuzz target and the
//! `bookclerk-plugin-source-audible` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! An input that starts with `f` is the URL-encoded body of the sign-in
//! form as a browser submits it; any other first byte is dropped and the
//! rest is a page Amazon answered.
//!
//! The invariants of a form, checked against a URL decoder of the oracle's
//! own:
//!
//! - the embedded page takes credentials exactly when the form has an
//!   `email` and no `other`: the last email, trimmed, and the last password
//!   exactly as typed; a page that is not embedded never takes any;
//! - the marketplace is the last one sent, else the default, and only a
//!   form with `restart` may replace a running sign-in.
//!
//! The invariants of a page:
//!
//! - the password is filled into the field named `password` and no other,
//!   and only when the page asks for it; the email is always filled; a page
//!   after the first is never filled without the password;
//! - an address with an authorization code gives that code; otherwise the
//!   answer is a message that is not blank or the page exactly as it came;
//! - the input as text inside Amazon's visible message box is the message
//!   with its white space collapsed; inside the templates its script may
//!   show it is no message; and beside a one-time code field the page goes
//!   to the browser.

use bookclerk_plugin_source_audible::{
    CredentialForm, Credentials, DeviceKind, LoginDefaults, SignedIn, SubmittedLogin,
};
use url::Url;

/// Largest input worth reading; Amazon's sign-in page is about 100 KiB, most
/// of it scripts.
pub const MAX_INPUT_BYTES: usize = 32 * 1024;

/// The marketplace the oracle's defaults name.
const DEFAULT_MARKETPLACE: &str = "uk";

/// What an input turned out to be, so the replay test can tell that the
/// checks on each kind ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// A form with an email and password for the guest to sign in with.
    TypedHere,
    /// A form that signs in on Amazon's own page.
    OnAmazon,
    /// A page whose form took the email and the password.
    Filled,
    /// A page whose form took the email alone.
    EmailOnly,
    /// A page without such a form, with a message of Amazon's.
    Refused,
    /// A page without such a form that goes to the browser.
    HandedOn,
}

/// Checks one input against every invariant.
///
/// # Returns
///
/// What the input was.
///
/// # Panics
///
/// Panics when the plugin breaks an invariant.
pub fn check(data: &[u8]) -> Outcome {
    match data.split_first() {
        Some((b'f', body)) => check_form(body),
        Some((_, page)) => check_page(&String::from_utf8_lossy(page)),
        None => check_page(""),
    }
}

/// The value of a hexadecimal digit.
fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// Decodes one name or value of a URL-encoded form, restated.
fn decode(raw: &[u8]) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        let escaped = match (byte, after) {
            (b'%', [high, low, tail @ ..]) => hex(*high)
                .zip(hex(*low))
                .map(|(high, low)| (high * 16 + low, tail)),
            _ => None,
        };
        match escaped {
            Some((decoded, tail)) => {
                out.push(decoded);
                rest = tail;
            }
            None if byte == b'+' => out.push(b' '),
            None => out.push(byte),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The defaults the guest serves with, embedded in the library or not.
fn defaults(embedded: bool) -> LoginDefaults {
    LoginDefaults {
        country_code: Some(DEFAULT_MARKETPLACE.to_owned()),
        device: DeviceKind::Android,
        username: false,
        name: None,
        marketplaces: None,
        default_marketplaces: None,
        plain: false,
        embedded,
        preselect: None,
    }
}

/// Checks a submitted form.
fn check_form(body: &[u8]) -> Outcome {
    let fields: Vec<(String, String)> = body
        .split(|&byte| byte == b'&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let mut halves = pair.splitn(2, |&byte| byte == b'=');
            let name = decode(halves.next().unwrap_or_default());
            (name, decode(halves.next().unwrap_or_default()))
        })
        .collect();
    let last = |name: &str| {
        fields
            .iter()
            .rev()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_str())
    };
    let expected = last("email")
        .filter(|_| last("other").is_none())
        .map(|email| (email.trim(), last("password").unwrap_or_default()));

    let read = SubmittedLogin::read(body, &defaults(true));
    assert!(
        read.credentials
            .as_ref()
            .map(|typed| (typed.email.as_str(), typed.password.as_str()))
            == expected,
        "the last email and password, or Amazon's page"
    );
    assert_eq!(
        read.marketplace,
        last("marketplace").unwrap_or(DEFAULT_MARKETPLACE)
    );
    assert_eq!(read.restart, last("restart").is_some());
    assert!(
        SubmittedLogin::read(body, &defaults(false))
            .credentials
            .is_none(),
        "only the embedded page takes credentials"
    );
    if expected.is_some() {
        Outcome::TypedHere
    } else {
        Outcome::OnAmazon
    }
}

/// Credentials with `password`.
fn typed(password: &str) -> Credentials {
    Credentials {
        email: "a@example.com".to_owned(),
        password: password.to_owned(),
    }
}

/// The page of a submit with an address that carries no code.
fn answered(html: &str) -> SignedIn {
    let url = Url::parse("https://www.amazon.com/ap/signin?arb=1").expect("a valid address");
    SignedIn::read(url, html.to_owned())
}

/// Checks a page of Amazon's.
fn check_page(html: &str) -> Outcome {
    let mut outcome = None;
    // Two different passwords, made from the page so that a run repeats.
    let password = html.len().to_string();
    let other_password = password.repeat(2);
    for first in [true, false] {
        let fill = |password: &str| CredentialForm::fill(html, first, &typed(password), "metadata");
        let (Some(form), Some(other)) = (fill(&password), fill(&other_password)) else {
            continue;
        };
        assert_eq!(
            form.inputs.get("email").map(String::as_str),
            Some("a@example.com")
        );
        assert_eq!(
            form.inputs.get("metadata1").map(String::as_str),
            Some("metadata")
        );
        // Two passwords fill the page alike but for the password's field.
        assert_eq!(form.action, other.action);
        assert_eq!(form.asks_password, other.asks_password);
        assert!(form.inputs.keys().eq(other.inputs.keys()));
        let differing: Vec<&str> = form
            .inputs
            .iter()
            .filter(|(name, value)| other.inputs.get(*name) != Some(*value))
            .map(|(name, _)| name.as_str())
            .collect();
        if form.asks_password {
            assert_eq!(differing, ["password"], "the password's own field");
            assert_eq!(form.inputs.get("password"), Some(&password));
        } else {
            assert!(differing.is_empty(), "a password nobody asked for");
            assert!(!form.inputs.contains_key("password"));
        }
        assert!(first || form.asks_password, "only a first page asks less");
        outcome = outcome.or(Some(if form.asks_password {
            Outcome::Filled
        } else {
            Outcome::EmailOnly
        }));
    }

    let landed = Url::parse("https://www.amazon.com/ap/maplanding?openid.oa2.authorization_code=C")
        .expect("a valid address");
    assert!(
        matches!(SignedIn::read(landed, html.to_owned()), SignedIn::Code(code) if code == "C"),
        "a code in the address is the answer whatever the page says"
    );
    let answer = match answered(html) {
        SignedIn::Refused(message) => {
            assert!(!message.trim().is_empty(), "a message says something");
            Outcome::Refused
        }
        SignedIn::Page { html: page, .. } => {
            assert_eq!(page, html, "the page goes on as it came");
            Outcome::HandedOn
        }
        SignedIn::Code(_) => panic!("a code from an address without one"),
    };

    check_message(html);
    outcome.unwrap_or(answer)
}

/// Checks the input as text in places of a page whose meaning is known.
fn check_message(input: &str) {
    // An HTML parser drops or replaces NUL, and that is not under test.
    let input = input.replace('\0', " ");
    let text = input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let message = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let alert = |attributes: &str| {
        format!("<div {attributes}><div class=\"a-alert-content\">{text}</div></div>")
    };
    let visible = alert("class=\"a-box a-alert a-alert-error\"");
    let templates = [
        alert("class=\"a-alert a-alert-error aok-hidden\""),
        alert("class=\"a-alert a-alert-error auth-client-side-message-box\""),
        alert("id=\"auth-alert-window\" class=\"a-alert a-alert-error\""),
        alert("id=\"auth-js-alert-box\" class=\"a-alert a-alert-error\""),
    ]
    .concat();

    match answered(&format!("{templates}{visible}")) {
        SignedIn::Refused(read) => assert_eq!(read, message, "Amazon's own words"),
        SignedIn::Page { .. } => assert!(message.is_empty(), "a visible message is a refusal"),
        SignedIn::Code(_) => panic!("a code from an address without one"),
    }
    assert!(
        matches!(answered(&templates), SignedIn::Page { .. }),
        "a template is no answer"
    );
    assert!(
        matches!(
            answered(&format!("{visible}<form><input name=\"otpCode\"></form>")),
            SignedIn::Page { .. }
        ),
        "a challenge goes to the browser"
    );
}
