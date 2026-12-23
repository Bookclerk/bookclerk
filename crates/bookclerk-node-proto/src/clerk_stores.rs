//! Store sign-in from a clerk: what a clerk asks its library, with its
//! library card, to connect one of the card's person's store accounts.
//!
//! A clerk is a client: it runs no plugin and opens no port, so the
//! library signs in to the store. The clerk's daemon calls three routes:
//!
//! | Route | Body | Answer |
//! |---|---|---|
//! | `GET` [`CLERK_STORES_PATH`] | | [`ClerkStores`] |
//! | `POST` [`CLERK_STORE_SIGN_IN_PATH`] | [`ClerkStoreSignIn`] | [`ClerkSignInPage`] |
//! | `POST` [`CLERK_STORE_PASSWORD_PATH`] | [`ClerkStorePassword`] | the status alone |
//!
//! A browser sign-in is answered with a one-use path on the library's own
//! origin, never an address elsewhere: the clerk joins it to the origin its
//! card is for and opens it in the system browser. The path is spent by its
//! first request, so the address a system hands its browser on a command
//! line is worth nothing afterwards.
//!
//! Each side reads what the other machine sent with a parser here: the
//! clerk the answers ([`parse_clerk_stores`], [`parse_clerk_sign_in_page`]),
//! the library the bodies ([`parse_clerk_store_sign_in`],
//! [`parse_clerk_store_password`]).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::is_store_id;

/// Lists the library's stores and the person's accounts on them.
pub const CLERK_STORES_PATH: &str = "/api/clerk/v1/stores";

/// Starts a browser sign-in to a store.
pub const CLERK_STORE_SIGN_IN_PATH: &str = "/api/clerk/v1/stores/sign-in";

/// Signs in to a store that takes an email and a password.
pub const CLERK_STORE_PASSWORD_PATH: &str = "/api/clerk/v1/stores/password";

/// Where a library serves browser sign-ins; a sign-in page's path is this,
/// `/` and [`SIGN_IN_TOKEN_LEN`] lowercase hexadecimal digits.
pub const STORE_SIGN_IN_MOUNT: &str = "/api/portal/sign-in";

/// Length of the token that ends a sign-in page's path, in characters.
pub const SIGN_IN_TOKEN_LEN: usize = 32;

/// Largest [`ClerkStores`] or [`ClerkSignInPage`] body, in bytes.
pub const MAX_CLERK_STORES_BYTES: usize = 128 * 1024;

/// Largest [`ClerkStoreSignIn`] or [`ClerkStorePassword`] body, in bytes:
/// room for every field at its limit, each character escaped.
pub const MAX_CLERK_STORE_REQUEST_BYTES: usize = 16 * 1024;

/// Longest email or password in a [`ClerkStorePassword`], in bytes.
pub const MAX_CLERK_STORE_CREDENTIAL_BYTES: usize = 1024;

/// Most stores one [`ClerkStores`] lists.
pub const MAX_CLERK_STORES: usize = 64;

/// Most connected accounts one [`ClerkStores`] lists.
pub const MAX_CLERK_STORE_ACCOUNTS: usize = 128;

/// Longest store name, account id or account label, in bytes.
pub const MAX_CLERK_STORE_TEXT_BYTES: usize = 256;

/// How a person signs in to a store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClerkStoreAuth {
    /// On the store's own page, in the browser.
    Browser,
    /// With an email and a password the library passes to the store.
    Password,
}

/// One store the library can connect accounts of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClerkStore {
    /// The store's id ([`is_store_id`]).
    #[schema(example = "audible")]
    pub id: String,
    /// The store's name.
    #[schema(example = "Audible")]
    pub name: String,
    /// How a person signs in to it.
    pub auth: ClerkStoreAuth,
    /// Whether the card's person has a browser sign-in to it open now.
    #[schema(example = false)]
    pub signing_in: bool,
}

/// One store account of the card's person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClerkStoreAccount {
    /// The store's id.
    #[schema(example = "audible")]
    pub store: String,
    /// The account's id at the store.
    #[schema(example = "amzn1.account.AEXAMPLE")]
    pub account_id: String,
    /// The account's label, when it has one.
    #[schema(example = "Riley")]
    pub label: Option<String>,
    /// Whether the library can use the account now; false once its sign-in
    /// ended, until the person signs in again.
    #[schema(example = true)]
    pub active: bool,
}

/// The stores a clerk may connect accounts of, and the accounts its card's
/// person has there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClerkStores {
    /// Whether the library's administrator lets the person connect accounts.
    #[schema(example = true)]
    pub may_connect: bool,
    /// The stores, at most [`MAX_CLERK_STORES`].
    pub stores: Vec<ClerkStore>,
    /// The person's accounts, at most [`MAX_CLERK_STORE_ACCOUNTS`].
    pub accounts: Vec<ClerkStoreAccount>,
}

/// Body of `POST` [`CLERK_STORE_SIGN_IN_PATH`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClerkStoreSignIn {
    /// The store to sign in to.
    #[schema(example = "audible")]
    pub store: String,
    /// Whether the clerk is an app that `bookclerk://` links open: the last
    /// page then offers the way back to it.
    #[schema(example = true)]
    pub app: bool,
}

/// Body of `POST` [`CLERK_STORE_PASSWORD_PATH`]. Its `Debug` prints neither
/// the email nor the password, and the password is zeroized when dropped.
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClerkStorePassword {
    /// The store to sign in to.
    #[schema(example = "libro")]
    pub store: String,
    /// The account's email or user name at the store.
    #[schema(example = "reader@example.com")]
    pub email: String,
    /// The account's password at the store; never logged.
    #[schema(value_type = String, example = "correct horse battery staple")]
    pub password: zeroize::Zeroizing<String>,
}

impl ClerkStoreSignIn {
    /// True when `store` is a store id ([`is_store_id`]).
    #[must_use]
    pub fn is_valid(&self) -> bool {
        is_store_id(&self.store)
    }
}

impl ClerkStorePassword {
    /// True when `store` is a store id ([`is_store_id`]) and the email and
    /// the password are each 1 to [`MAX_CLERK_STORE_CREDENTIAL_BYTES`]
    /// bytes.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let fits = |text: &str| (1..=MAX_CLERK_STORE_CREDENTIAL_BYTES).contains(&text.len());
        is_store_id(&self.store) && fits(&self.email) && fits(&self.password)
    }
}

impl std::fmt::Debug for ClerkStorePassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClerkStorePassword")
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

/// Answer of `POST` [`CLERK_STORE_SIGN_IN_PATH`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClerkSignInPage {
    /// The one-use path to open on the library's origin
    /// ([`is_sign_in_page_path`]).
    #[schema(example = "/api/portal/sign-in/3f9a1c7e5b2d4a6f8e0c1b3d5f7a9c2e")]
    pub path: String,
}

/// True for the path of a sign-in page: [`STORE_SIGN_IN_MOUNT`], `/` and
/// [`SIGN_IN_TOKEN_LEN`] lowercase hexadecimal digits, and nothing after.
#[must_use]
pub fn is_sign_in_page_path(path: &str) -> bool {
    path.strip_prefix(STORE_SIGN_IN_MOUNT)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|token| {
            token.len() == SIGN_IN_TOKEN_LEN
                && token
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// True for text a clerk shows: 1 to [`MAX_CLERK_STORE_TEXT_BYTES`] bytes
/// with no control characters.
#[must_use]
pub fn is_clerk_store_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_CLERK_STORE_TEXT_BYTES
        && !text.chars().any(char::is_control)
}

/// Reads a library's `GET` [`CLERK_STORES_PATH`] answer on the clerk.
///
/// The body is at most [`MAX_CLERK_STORES_BYTES`] of one JSON object with
/// the fields of [`ClerkStores`], none written twice: at most
/// [`MAX_CLERK_STORES`] stores with distinct ids ([`is_store_id`]) and at
/// most [`MAX_CLERK_STORE_ACCOUNTS`] accounts, every name, account id and
/// label passing [`is_clerk_store_text`]. Keys it does not know are
/// ignored, so a newer library can add to the answer.
///
/// # Arguments
///
/// * `body` - The answer's bytes.
///
/// # Returns
///
/// The stores, or `None` when the answer breaks any rule.
#[must_use]
pub fn parse_clerk_stores(body: &[u8]) -> Option<ClerkStores> {
    let answer: ClerkStores = parse_object(body, |answer| {
        objects(&answer["stores"], |store| store["auth"].is_string())
            && objects(&answer["accounts"], |_| true)
    })?;
    let mut ids = std::collections::BTreeSet::new();
    let stores_ok = answer.stores.len() <= MAX_CLERK_STORES
        && answer.stores.iter().all(|store| {
            is_store_id(&store.id)
                && is_clerk_store_text(&store.name)
                && ids.insert(store.id.as_str())
        });
    let accounts_ok = answer.accounts.len() <= MAX_CLERK_STORE_ACCOUNTS
        && answer.accounts.iter().all(|account| {
            is_store_id(&account.store)
                && is_clerk_store_text(&account.account_id)
                && account.label.as_deref().is_none_or(is_clerk_store_text)
        });
    (stores_ok && accounts_ok).then_some(answer)
}

/// Reads a library's `POST` [`CLERK_STORE_SIGN_IN_PATH`] answer on the
/// clerk: at most [`MAX_CLERK_STORES_BYTES`] of one JSON object with one
/// `path`, passing [`is_sign_in_page_path`]. Other keys are ignored.
///
/// # Arguments
///
/// * `body` - The answer's bytes.
///
/// # Returns
///
/// The page, or `None` when the answer breaks any rule.
#[must_use]
pub fn parse_clerk_sign_in_page(body: &[u8]) -> Option<ClerkSignInPage> {
    let page: ClerkSignInPage = parse_object(body, |_| true)?;
    is_sign_in_page_path(&page.path).then_some(page)
}

/// Reads a clerk's `POST` [`CLERK_STORE_SIGN_IN_PATH`] body on the library:
/// at most [`MAX_CLERK_STORE_REQUEST_BYTES`] of one JSON object with exactly
/// the fields of [`ClerkStoreSignIn`], each once, passing
/// [`ClerkStoreSignIn::is_valid`].
///
/// # Arguments
///
/// * `body` - The request's bytes.
///
/// # Returns
///
/// The request, or `None` when the body breaks any rule.
#[must_use]
pub fn parse_clerk_store_sign_in(body: &[u8]) -> Option<ClerkStoreSignIn> {
    parse_request(body).filter(ClerkStoreSignIn::is_valid)
}

/// Reads a clerk's `POST` [`CLERK_STORE_PASSWORD_PATH`] body on the library:
/// at most [`MAX_CLERK_STORE_REQUEST_BYTES`] of one JSON object with exactly
/// the fields of [`ClerkStorePassword`], each once, passing
/// [`ClerkStorePassword::is_valid`].
///
/// # Arguments
///
/// * `body` - The request's bytes.
///
/// # Returns
///
/// The request, or `None` when the body breaks any rule.
#[must_use]
pub fn parse_clerk_store_password(body: &[u8]) -> Option<ClerkStorePassword> {
    parse_request(body).filter(ClerkStorePassword::is_valid)
}

/// One flat JSON object of at most [`MAX_CLERK_STORE_REQUEST_BYTES`] as `T`.
///
/// A derived struct also reads an array of its fields, so the body must
/// open an object. Unlike [`parse_object`] this makes no second copy of the
/// fields, one of which may be a password.
fn parse_request<T: serde::de::DeserializeOwned>(body: &[u8]) -> Option<T> {
    let object = body.trim_ascii_start().starts_with(b"{");
    (object && body.len() <= MAX_CLERK_STORE_REQUEST_BYTES)
        .then(|| serde_json::from_slice(body).ok())
        .flatten()
}

/// One JSON object of at most [`MAX_CLERK_STORES_BYTES`] as `T`.
///
/// A derived struct also reads an array of its fields, and a unit variant
/// an object naming it, so the value's shape is checked first; the typed
/// read then refuses a field written twice.
fn parse_object<T: serde::de::DeserializeOwned>(
    body: &[u8],
    shape: impl FnOnce(&Value) -> bool,
) -> Option<T> {
    if body.len() > MAX_CLERK_STORES_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(body).ok()?;
    if !(value.is_object() && shape(&value)) {
        return None;
    }
    serde_json::from_slice(body).ok()
}

/// True for an array of objects that all pass `check`.
fn objects(value: &Value, check: impl Fn(&Value) -> bool) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(|item| item.is_object() && check(item)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stores() -> ClerkStores {
        ClerkStores {
            may_connect: true,
            stores: vec![ClerkStore {
                id: "audible".into(),
                name: "Audible".into(),
                auth: ClerkStoreAuth::Browser,
                signing_in: false,
            }],
            accounts: vec![ClerkStoreAccount {
                store: "audible".into(),
                account_id: "a1".into(),
                label: None,
                active: true,
            }],
        }
    }

    #[test]
    fn stores_round_trip_and_broken_ones_are_refused() {
        let text = serde_json::to_vec(&stores()).unwrap();
        assert_eq!(parse_clerk_stores(&text), Some(stores()));
        let broken: [fn(&mut ClerkStores); 7] = [
            |s| s.stores[0].id = "Audible".into(),
            |s| s.stores[0].name = "a\u{7}".into(),
            |s| s.stores.push(s.stores[0].clone()),
            |s| s.stores[0].name.clear(),
            |s| s.accounts[0].account_id = "x".repeat(MAX_CLERK_STORE_TEXT_BYTES + 1),
            |s| s.accounts[0].label = Some(String::new()),
            |s| s.accounts = vec![s.accounts[0].clone(); MAX_CLERK_STORE_ACCOUNTS + 1],
        ];
        for breaks in broken {
            let mut answer = stores();
            breaks(&mut answer);
            let text = serde_json::to_vec(&answer).unwrap();
            assert_eq!(parse_clerk_stores(&text), None, "{answer:?}");
        }
        for refused in [
            "[true,[],[]]",
            "{}",
            r#"{"may_connect":true,"may_connect":true,"stores":[],"accounts":[]}"#,
            r#"{"may_connect":true,"stores":[["a","A","browser",false]],"accounts":[]}"#,
            r#"{"may_connect":true,"stores":[{"id":"a","name":"A","auth":{"browser":null},"signing_in":false}],"accounts":[]}"#,
        ] {
            assert_eq!(parse_clerk_stores(refused.as_bytes()), None, "{refused}");
        }
        let newer = r#"{"may_connect":true,"stores":[],"accounts":[],"later":1}"#;
        assert!(parse_clerk_stores(newer.as_bytes()).is_some());
    }

    #[test]
    fn a_sign_in_page_is_only_a_token_path() {
        let token = "0123456789abcdef0123456789abcdef";
        let read = |path: &str| {
            parse_clerk_sign_in_page(serde_json::json!({ "path": path }).to_string().as_bytes())
        };
        let path = format!("{STORE_SIGN_IN_MOUNT}/{token}");
        assert_eq!(read(&path), Some(ClerkSignInPage { path: path.clone() }));
        for refused in [
            "https://evil.example/".to_owned(),
            format!("//evil.example{path}"),
            format!("{path}/next"),
            format!("{path}?x=1"),
            format!("{STORE_SIGN_IN_MOUNT}/{}", token.to_uppercase()),
            format!("{STORE_SIGN_IN_MOUNT}/../../{token}"),
            STORE_SIGN_IN_MOUNT.to_owned(),
        ] {
            assert_eq!(read(&refused), None, "{refused}");
        }
    }

    #[test]
    fn a_request_has_exactly_its_fields_within_their_limits() {
        let sign_in = parse_clerk_store_sign_in(br#" {"store":"audible","app":true}"#);
        assert!(sign_in.is_some_and(|request| request.app && request.store == "audible"));
        for refused in [
            r#"["audible",true]"#,
            r#"{"store":"audible"}"#,
            r#"{"store":"Audible","app":true}"#,
            r#"{"store":"audible","app":true,"app":true}"#,
            r#"{"store":"audible","app":true,"later":1}"#,
        ] {
            assert_eq!(parse_clerk_store_sign_in(refused.as_bytes()), None);
        }
        let password = |email: &str, password: &str| {
            let body = serde_json::json!({"store": "libro", "email": email, "password": password});
            parse_clerk_store_password(body.to_string().as_bytes()).is_some()
        };
        // Every byte escaped to six still fits the body.
        let longest = "\u{1}".repeat(MAX_CLERK_STORE_CREDENTIAL_BYTES);
        assert!(password(&longest, &longest));
        assert!(!password("", "x") && !password("x", ""));
        assert!(!password("x", &format!("{longest}x")));
    }

    #[test]
    fn a_password_never_prints() {
        let body = ClerkStorePassword {
            store: "libro".into(),
            email: "reader@example.com".into(),
            password: zeroize::Zeroizing::new("hunter2".into()),
        };
        let printed = format!("{body:?}");
        assert!(!printed.contains("hunter2") && !printed.contains("reader"));
    }
}
