//! Sans-IO rules for the browser sign-in the host serves on the library's
//! own origin (`SignInOffer`, `ContentSource.loginRequest`).
//!
//! The host serves a storefront's sign-in pages under a path it chose and
//! hands each browser request to the guest. These checks decide what of the
//! browser's request the guest sees and what of the guest's answer the
//! browser gets. They run over plain values so the fuzz target and the unit
//! tests drive the code the host runs.

use crate::generated::{OriginHeader, SignInField, SignInFieldKind, SignInForm, SignInResponse};
use crate::limits::{
    MAX_SIGN_IN_FIELD_OPTIONS, MAX_SIGN_IN_FORM_FIELDS, MAX_SIGN_IN_FORM_TEXT_BYTES,
    MAX_SIGN_IN_HEADERS, MAX_SIGN_IN_HEADER_BYTES, MAX_SIGN_IN_PATH_BYTES,
    MAX_SIGN_IN_RESPONSE_BODY_BYTES, MAX_SIGN_IN_TARGET_BYTES,
};
use crate::origin::{is_field_value, is_origin_form, named};
use crate::sockets::is_token;
use crate::{PluginError, Result};

/// Content-Security-Policy of every page the host serves for a sign-in.
///
/// `sandbox` without `allow-same-origin` gives the page an opaque origin:
/// its scripts cannot read the library's cookies or storage, and requests
/// it makes to the library are cross-site, so they carry no session. The
/// storefront's own pages (or a proxied store's, with scripts, styles and
/// images from the store) still render, run scripts and post forms back
/// under the sign-in path. No other site may frame the page.
pub const SIGN_IN_CSP: &str = "sandbox allow-scripts allow-forms allow-popups \
     allow-popups-to-escape-sandbox allow-top-navigation-by-user-activation; \
     default-src https: data: blob: 'unsafe-inline' 'unsafe-eval'; \
     form-action 'self' https:; base-uri 'none'; object-src 'none'; \
     frame-ancestors 'none'";

/// Response headers the host sets on every sign-in answer, after the
/// guest's: the policy above, no referrer (the path carries the token), no
/// content sniffing and no caching.
pub const SIGN_IN_SECURITY_HEADERS: &[(&str, &str)] = &[
    ("content-security-policy", SIGN_IN_CSP),
    ("referrer-policy", "no-referrer"),
    ("x-content-type-options", "nosniff"),
    ("cache-control", "no-store"),
    ("cross-origin-opener-policy", "same-origin"),
];

/// Request header fields the host never forwards: the library's own sign-in
/// (`cookie`, `authorization`), the authority and client address (the
/// host's to state), framing the host recomputes, and the connection.
const DROPPED_REQUEST_HEADERS: &[&str] = &[
    "authorization",
    "connection",
    "content-length",
    "cookie",
    "forwarded",
    "host",
    "keep-alive",
    "origin",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "via",
    "x-real-ip",
];

/// Response header fields of the guest's answer the host keeps. Everything
/// else, `set-cookie` above all, is dropped.
const KEPT_RESPONSE_HEADERS: &[&str] = &["content-type", "location"];

/// Checks the path the host offers (`SignInOffer.path`).
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the path is empty, longer than
/// `maxSignInPathBytes`, not origin form, ends in `/`, or carries a query.
pub fn check_sign_in_path(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > MAX_SIGN_IN_PATH_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in path must be 1 to {MAX_SIGN_IN_PATH_BYTES} bytes"
        )));
    }
    if !is_origin_form(path) || path.ends_with('/') || path.contains('?') {
        return Err(PluginError::invalid_params(
            "sign-in path must be an origin-form path with no query or trailing slash",
        ));
    }
    Ok(())
}

/// True when `target` (path and query in origin form) is the sign-in path
/// itself or lies under it.
///
/// # Arguments
///
/// * `target` - Path and optional query.
/// * `path` - The offered sign-in path.
#[must_use]
pub fn is_under_sign_in_path(target: &str, path: &str) -> bool {
    if path.is_empty() || !is_origin_form(target) {
        return false;
    }
    let Some(rest) = target.strip_prefix(path) else {
        return false;
    };
    let Some(first) = rest.bytes().next() else {
        return true;
    };
    if first != b'/' && first != b'?' {
        return false;
    }
    // A dot segment would let the browser resolve the address out from
    // under the path, as would an encoded one or a backslash (which
    // browsers read as `/` in an `https` URL).
    let path_part = rest.split('?').next().unwrap_or_default();
    !path_part.contains('\\')
        && !path_part
            .split('/')
            .any(|segment| segment == ".." || segment == "." || segment.contains('%'))
}

/// True for an absolute `https://` URL with a host and no credentials,
/// spaces or control characters.
fn is_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if !url.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty() && !authority.contains('@') && !authority.contains('\\')
}

/// True when the guest may send the browser to `url`: the sign-in path or a
/// path under it, or an absolute `https://` URL (the provider's own page).
///
/// # Arguments
///
/// * `url` - The `loginStart` URL or a `location` header.
/// * `path` - The offered sign-in path.
#[must_use]
pub fn sign_in_url_ok(url: &str, path: &str) -> bool {
    is_under_sign_in_path(url, path) || is_https_url(url)
}

/// Picks the browser request header fields the guest may see.
///
/// Drops credentials, the authority, forwarding and connection fields,
/// names that are not HTTP tokens and values that are not visible ASCII;
/// stops at `maxSignInHeaders` fields or `maxSignInHeaderBytes`.
///
/// # Arguments
///
/// * `headers` - The browser's fields, in order, as name and raw value.
///
/// # Returns
///
/// The fields to forward, names lowercase.
pub fn forwarded_request_headers<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> Vec<OriginHeader> {
    let mut out = Vec::new();
    let mut total = 0usize;
    for (name, value) in headers {
        if out.len() >= MAX_SIGN_IN_HEADERS as usize {
            break;
        }
        let name = name.to_ascii_lowercase();
        if !is_token(&name)
            || named(&name, DROPPED_REQUEST_HEADERS)
            || name.starts_with("x-forwarded-")
        {
            continue;
        }
        let Ok(value) = std::str::from_utf8(value) else {
            continue;
        };
        if !is_field_value(value) {
            continue;
        }
        let next = total.saturating_add(name.len()).saturating_add(value.len());
        if next > MAX_SIGN_IN_HEADER_BYTES as usize {
            break;
        }
        total = next;
        out.push(OriginHeader {
            name,
            value: value.to_owned(),
        });
    }
    out
}

/// Checks a browser request target before the host forwards it.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when it is longer than
/// `maxSignInTargetBytes` or not under the sign-in path.
pub fn check_sign_in_target(target: &str, path: &str) -> Result<()> {
    if target.len() > MAX_SIGN_IN_TARGET_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in request target exceeds {MAX_SIGN_IN_TARGET_BYTES} bytes"
        )));
    }
    if !is_under_sign_in_path(target, path) {
        return Err(PluginError::invalid_params(
            "sign-in request target is not under the sign-in path",
        ));
    }
    Ok(())
}

/// The part of a guest's [`SignInResponse`] the host serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedSignIn {
    /// HTTP status code, 200 to 599.
    pub status: u16,
    /// The kept fields (`content-type`, `location`), names lowercase; the
    /// host adds [`SIGN_IN_SECURITY_HEADERS`] after them.
    pub headers: Vec<OriginHeader>,
    /// The body, at most `maxSignInResponseBodyBytes`.
    pub body: Vec<u8>,
    /// Whether the browser's part is over; the host then serves its own
    /// finish page rather than `headers` and `body`.
    pub finished: bool,
    /// The form the host shows rather than `headers` and `body`.
    pub form: Option<SignInForm>,
}

/// Name the second button of a [`SignInForm`] sends, which no field may use.
pub const SIGN_IN_OTHER_FIELD: &str = "other";

/// What the name of a username field starts with on the page the host writes for a
/// [`SignInForm`]. A plugin's
/// own names hold no `.`, so a submitted form tells which values are
/// credentials whatever the plugin called them.
pub const SIGN_IN_USERNAME_PREFIX: &str = "username.";

/// As [`SIGN_IN_USERNAME_PREFIX`], for a password field.
pub const SIGN_IN_PASSWORD_PREFIX: &str = "password.";

/// A form of the host's page as the browser sent it.
pub struct SubmittedForm {
    /// The fields under the plugin's names, without those left out.
    pub fields: Vec<(String, String)>,
    /// The first username sent.
    pub username: Option<String>,
    /// The passwords sent, without empty ones.
    pub passwords: Vec<String>,
}

impl SubmittedForm {
    /// Reads `body` when it is a form of the host's page.
    ///
    /// The second button sends the browser on without signing in here, so
    /// with it the credentials a browser filled in are left out.
    #[must_use]
    pub fn read(body: &[u8]) -> Option<Self> {
        let pairs: Vec<_> = form_urlencoded::parse(body).collect();
        let is_credential = |name: &str| {
            name.starts_with(SIGN_IN_USERNAME_PREFIX) || name.starts_with(SIGN_IN_PASSWORD_PREFIX)
        };
        if !pairs.iter().any(|(name, _)| is_credential(name)) {
            return None;
        }
        let other = pairs.iter().any(|(name, _)| name == SIGN_IN_OTHER_FIELD);
        let mut form = Self {
            fields: Vec::with_capacity(pairs.len()),
            username: None,
            passwords: Vec::new(),
        };
        for (name, value) in pairs {
            if other && is_credential(&name) {
                continue;
            }
            let name = if let Some(name) = name.strip_prefix(SIGN_IN_USERNAME_PREFIX) {
                form.username.get_or_insert_with(|| value.trim().to_owned());
                name.to_owned()
            } else if let Some(name) = name.strip_prefix(SIGN_IN_PASSWORD_PREFIX) {
                if !value.is_empty() {
                    form.passwords.push(value.to_string());
                }
                name.to_owned()
            } else {
                name.into_owned()
            };
            form.fields.push((name, value.into_owned()));
        }
        Some(form)
    }

    /// The body the plugin gets, with its own field names.
    #[must_use]
    pub fn into_body(self) -> Vec<u8> {
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs(self.fields)
            .finish()
            .into_bytes()
    }
}

/// Checks a form the guest asks the host to show (`SignInResponse.form`).
///
/// # Arguments
///
/// * `form` - The guest's form.
/// * `path` - The offered sign-in path.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the form posts outside the sign-in
/// path, a text is longer than `maxSignInFormTextBytes` or holds a control
/// character, a label is empty, the fields break their count, name or kind
/// rules, or a password field carries a value. Values are never echoed.
pub fn check_sign_in_form(form: &SignInForm, path: &str) -> Result<()> {
    let refuse = |what: &str| Err(PluginError::invalid_params(format!("sign-in form {what}")));
    check_sign_in_target(&form.action, path)?;
    let texts = [
        form.note.as_deref(),
        form.error.as_deref(),
        form.other_label.as_deref(),
    ];
    if !texts.into_iter().flatten().all(is_form_text) || !is_form_label(&form.submit_label) {
        return refuse("text is empty, too long or has control characters");
    }
    if form.fields.is_empty() || form.fields.len() > MAX_SIGN_IN_FORM_FIELDS as usize {
        return refuse("must have 1 to `maxSignInFormFields` fields");
    }
    for (at, field) in form.fields.iter().enumerate() {
        check_sign_in_field(field)?;
        if form.fields[..at]
            .iter()
            .any(|other| other.name == field.name)
        {
            return refuse("repeats a field name");
        }
    }
    Ok(())
}

/// Checks one field of [`check_sign_in_form`] on its own.
///
/// # Errors
///
/// [`PluginError`] with the invalid-params code when the field's name, texts,
/// options or value break the form's rules.
fn check_sign_in_field(field: &SignInField) -> Result<()> {
    let refuse = |what: &str| Err(PluginError::invalid_params(format!("sign-in field {what}")));
    let name_ok = !field.name.is_empty()
        && field.name.len() <= MAX_SIGN_IN_FORM_TEXT_BYTES as usize
        && field.name != SIGN_IN_OTHER_FIELD
        && field
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !name_ok {
        return refuse("name is not letters, digits and `_`");
    }
    let hidden = field.kind == SignInFieldKind::Hidden;
    if !(is_form_label(&field.label) || hidden && field.label.is_empty())
        || !field.value.as_deref().is_none_or(is_form_text)
    {
        return refuse("text is empty, too long or has control characters");
    }
    match field.kind {
        SignInFieldKind::Password if field.value.is_some() => {
            return refuse("of kind `password` carries a value");
        }
        SignInFieldKind::Choice => {
            if field.options.is_empty() || field.options.len() > MAX_SIGN_IN_FIELD_OPTIONS as usize
            {
                return refuse("of kind `choice` must have 1 to `maxSignInFieldOptions` options");
            }
            if !field
                .options
                .iter()
                .all(|option| is_form_text(&option.value) && is_form_label(&option.label))
            {
                return refuse("option text is empty, too long or has control characters");
            }
            return Ok(());
        }
        SignInFieldKind::Password | SignInFieldKind::Username | SignInFieldKind::Hidden => {}
    }
    if !field.options.is_empty() {
        return refuse("has options but is not of kind `choice`");
    }
    Ok(())
}

/// True for form text within its size with no control character.
fn is_form_text(text: &str) -> bool {
    text.len() <= MAX_SIGN_IN_FORM_TEXT_BYTES as usize && !text.chars().any(char::is_control)
}

/// True for [`is_form_text`] a person can read: not blank.
fn is_form_label(text: &str) -> bool {
    is_form_text(text) && !text.trim().is_empty()
}

/// Checks a guest's answer to one sign-in request and keeps what the host
/// serves.
///
/// # Arguments
///
/// * `response` - The guest's answer.
/// * `path` - The offered sign-in path.
///
/// # Returns
///
/// The status, the kept headers, the body and whether the sign-in is over.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the status is outside 200 to 599,
/// the body is longer than `maxSignInResponseBodyBytes`, the headers break
/// the count, size or syntax rules, a `location` leads anywhere but under
/// the sign-in path or to an `https://` URL, or there is more than one form
/// or one [`check_sign_in_form`] refuses. Values are never echoed.
pub fn check_sign_in_response(response: SignInResponse, path: &str) -> Result<ServedSignIn> {
    if !(200..=599).contains(&response.status) {
        return Err(PluginError::invalid_params(format!(
            "sign-in answer status {} is outside 200 to 599",
            response.status
        )));
    }
    if response.body.len() > MAX_SIGN_IN_RESPONSE_BODY_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in answer body exceeds {MAX_SIGN_IN_RESPONSE_BODY_BYTES} bytes"
        )));
    }
    if response.headers.len() > MAX_SIGN_IN_HEADERS as usize {
        return Err(PluginError::invalid_params(format!(
            "sign-in answer headers exceed {MAX_SIGN_IN_HEADERS}"
        )));
    }
    let mut total = 0usize;
    let mut kept = Vec::new();
    for header in response.headers {
        total = total
            .saturating_add(header.name.len())
            .saturating_add(header.value.len());
        if total > MAX_SIGN_IN_HEADER_BYTES as usize {
            return Err(PluginError::invalid_params(format!(
                "sign-in answer headers exceed {MAX_SIGN_IN_HEADER_BYTES} bytes"
            )));
        }
        if !is_token(&header.name) || !is_field_value(&header.value) {
            return Err(PluginError::invalid_params(
                "a sign-in answer header is not a valid field",
            ));
        }
        let name = header.name.to_ascii_lowercase();
        if !named(&name, KEPT_RESPONSE_HEADERS) {
            continue;
        }
        if kept.iter().any(|h: &OriginHeader| h.name == name) {
            return Err(PluginError::invalid_params(format!(
                "sign-in answer repeats `{name}`"
            )));
        }
        if name == "location" && !sign_in_url_ok(&header.value, path) {
            return Err(PluginError::invalid_params(
                "sign-in answer redirects outside the sign-in path",
            ));
        }
        kept.push(OriginHeader {
            name,
            value: header.value,
        });
    }
    let mut forms = response.form.into_iter();
    let form = forms.next();
    if forms.next().is_some() {
        return Err(PluginError::invalid_params(
            "a sign-in answer has more than one form",
        ));
    }
    if let Some(form) = &form {
        check_sign_in_form(form, path)?;
    }
    Ok(ServedSignIn {
        status: response.status,
        headers: kept,
        body: response.body,
        finished: response.finished,
        form,
    })
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
mod tests {
    use super::*;

    const PATH: &str = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";

    fn header(name: &str, value: &str) -> OriginHeader {
        OriginHeader {
            name: name.into(),
            value: value.into(),
        }
    }

    #[test]
    fn paths_must_be_plain_origin_form() {
        check_sign_in_path(PATH).expect("ok");
        for bad in ["", "x", "/a/", "/a?b", "//evil", "/a b"] {
            check_sign_in_path(bad).expect_err(bad);
        }
        check_sign_in_path(&format!("/{}", "a".repeat(400))).expect_err("long");
    }

    #[test]
    fn targets_stay_under_the_path() {
        assert!(is_under_sign_in_path(PATH, PATH));
        assert!(is_under_sign_in_path(&format!("{PATH}/"), PATH));
        assert!(is_under_sign_in_path(
            &format!("{PATH}/ap/signin?x=1"),
            PATH
        ));
        assert!(is_under_sign_in_path(&format!("{PATH}?x=/../"), PATH));
        assert!(!is_under_sign_in_path(&format!("{PATH}x"), PATH));
        assert!(!is_under_sign_in_path(
            &format!("{PATH}/../../status"),
            PATH
        ));
        assert!(!is_under_sign_in_path(&format!("{PATH}/%2e%2e/x"), PATH));
        assert!(!is_under_sign_in_path(
            &format!("{PATH}/..\\..\\status"),
            PATH
        ));
        assert!(!is_under_sign_in_path("/api/status", PATH));
        assert!(!is_under_sign_in_path(PATH, ""));
        check_sign_in_target(&format!("{PATH}/{}", "a".repeat(9000)), PATH).expect_err("long");
    }

    #[test]
    fn urls_are_the_path_or_https() {
        assert!(sign_in_url_ok(&format!("{PATH}/"), PATH));
        assert!(sign_in_url_ok("https://www.amazon.com/ap/signin?x=1", PATH));
        for bad in [
            "http://www.amazon.com/",
            "https://",
            "https://user@evil.example/",
            "https://a b/",
            "javascript:alert(1)",
            "//evil.example/",
            "/api/status",
        ] {
            assert!(!sign_in_url_ok(bad, PATH), "{bad}");
        }
    }

    #[test]
    fn request_headers_lose_credentials_and_forwarding() {
        let raw: Vec<(&str, &[u8])> = vec![
            ("Cookie", b"bookclerk_session=secret"),
            ("Authorization", b"Bearer t"),
            ("Host", b"books.example.com"),
            ("X-Forwarded-For", b"1.2.3.4"),
            ("Origin", b"null"),
            ("Accept", b"text/html"),
            ("User-Agent", b"Mozilla/5.0"),
            ("X-Bad", b"\xff"),
            ("Bad Name", b"x"),
        ];
        let kept = forwarded_request_headers(raw);
        let names: Vec<&str> = kept.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["accept", "user-agent"]);
    }

    #[test]
    fn responses_keep_only_safe_fields() {
        let served = check_sign_in_response(
            SignInResponse {
                status: 302,
                headers: vec![
                    header("Set-Cookie", "a=b"),
                    header("Content-Type", "text/html"),
                    header("Location", &format!("{PATH}/next")),
                    header("Content-Security-Policy", "default-src *"),
                ],
                body: b"<p>hi</p>".to_vec(),
                finished: true,
                form: vec![],
            },
            PATH,
        )
        .expect("served");
        assert!(served.finished);
        assert_eq!(
            served.headers,
            vec![
                header("content-type", "text/html"),
                header("location", &format!("{PATH}/next")),
            ]
        );
    }

    /// A form with a user name and a password field.
    fn form() -> SignInForm {
        let field = |name: &str, kind| SignInField {
            name: name.into(),
            label: name.into(),
            kind,
            value: None,
            options: vec![],
        };
        SignInForm {
            action: format!("{PATH}/start"),
            note: None,
            error: Some("Wrong <password>".into()),
            fields: vec![
                field("email", SignInFieldKind::Username),
                field("password", SignInFieldKind::Password),
            ],
            submit_label: "Sign in".into(),
            other_label: None,
        }
    }

    #[test]
    fn forms_keep_their_rules() {
        check_sign_in_form(&form(), PATH).expect("ok");
        let refused = |what: &str, change: &dyn Fn(&mut SignInForm)| {
            let mut form = form();
            change(&mut form);
            check_sign_in_form(&form, PATH).expect_err(what);
        };
        refused("away", &|f| f.action = "/api/auth/logout".into());
        refused("absolute", &|f| f.action = "https://evil.example/".into());
        refused("no fields", &|f| f.fields.clear());
        refused("many fields", &|f| {
            f.fields = (0..17)
                .map(|at| SignInField {
                    name: format!("f{at}"),
                    ..f.fields[0].clone()
                })
                .collect();
        });
        refused("no label", &|f| f.submit_label = " ".into());
        refused("no field label", &|f| f.fields[0].label.clear());
        refused("long note", &|f| f.note = Some("a".repeat(1025)));
        refused("control", &|f| f.note = Some("a\u{1b}b".into()));
        refused("repeat", &|f| f.fields[1].name = "email".into());
        refused("reserved", &|f| f.fields[0].name = "other".into());
        refused("markup name", &|f| f.fields[0].name = "a\"b".into());
        refused("password value", &|f| f.fields[1].value = Some("x".into()));
        refused("no options", &|f| {
            f.fields[0].kind = SignInFieldKind::Choice
        });
        refused("stray options", &|f| {
            f.fields[0].options = vec![crate::SignInFieldOption {
                value: "us".into(),
                label: "US".into(),
            }];
        });
        let answer = |form| SignInResponse {
            status: 200,
            form,
            ..SignInResponse::default()
        };
        let served = check_sign_in_response(answer(vec![form()]), PATH).expect("served");
        assert_eq!(served.form, Some(form()));
        check_sign_in_response(answer(vec![form(), form()]), PATH).expect_err("two");
    }

    #[test]
    fn a_submitted_form_tells_its_credentials() {
        assert!(SubmittedForm::read(b"email=a&password=b").is_none());
        let form =
            SubmittedForm::read(b"again=1&username.email=a%40b+&password.pw=p%26w&password.empty=")
                .expect("a form");
        assert_eq!(form.username.as_deref(), Some("a@b"));
        assert_eq!(form.passwords, ["p&w"]);
        assert_eq!(form.into_body(), b"again=1&email=a%40b+&pw=p%26w&empty=");
        let other =
            SubmittedForm::read(b"again=1&username.email=a&password.pw=b&other=1").expect("a form");
        assert!(other.passwords.is_empty() && other.username.is_none());
        assert_eq!(other.into_body(), b"again=1&other=1");
    }

    #[test]
    fn responses_refuse_escapes_and_oversize() {
        let answer = |status: u16, headers: Vec<OriginHeader>, body: usize| SignInResponse {
            status,
            headers,
            body: vec![b'x'; body],
            finished: false,
            form: vec![],
        };
        check_sign_in_response(answer(101, vec![], 0), PATH).expect_err("101");
        check_sign_in_response(answer(600, vec![], 0), PATH).expect_err("600");
        check_sign_in_response(
            answer(302, vec![header("location", "/api/auth/logout")], 0),
            PATH,
        )
        .expect_err("escape");
        check_sign_in_response(
            answer(
                200,
                vec![header("content-type", "a"), header("content-type", "b")],
                0,
            ),
            PATH,
        )
        .expect_err("repeat");
        check_sign_in_response(
            answer(200, vec![], MAX_SIGN_IN_RESPONSE_BODY_BYTES as usize + 1),
            PATH,
        )
        .expect_err("body");
        check_sign_in_response(answer(200, vec![header("x", "a\nb")], 0), PATH).expect_err("value");
    }
}
