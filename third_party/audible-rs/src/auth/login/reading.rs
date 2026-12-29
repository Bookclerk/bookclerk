//! What the embedded sign-in reads from bytes others control, without I/O:
//! the config form a browser submits ([`SubmittedLogin`]), the form on
//! Amazon's page the email and password go into ([`CredentialForm`]) and
//! the page a submit led to ([`SignedIn`]).
//!
//! Public so Bookclerk's `audible_sign_in` fuzz target and its replay test
//! drive the code the login server runs.

use std::collections::BTreeMap;

use url::Url;

use super::LoginDefaults;
use super::challenge::Challenge;
use super::internal::auth_code;
use super::page::Page;
use crate::auth::device::DeviceKind;

/// The config form as a browser submitted it.
pub struct SubmittedLogin {
    /// The chosen country code, not yet looked up; empty when none was sent
    /// and there is no default.
    pub marketplace: String,
    /// The device profile to register as.
    pub device: DeviceKind,
    /// Whether to sign in with a pre-merger Audible username.
    pub username: bool,
    /// Whether to write the auth file unencrypted.
    pub plain: bool,
    /// Whether this form may replace a sign-in that is already running.
    pub restart: bool,
    /// The name for the account, when one was given.
    pub name: Option<String>,
    /// CSV of the marketplaces the account owns books on.
    pub marketplaces: Option<String>,
    /// CSV subset of `marketplaces` used by default.
    pub default_marketplaces: Option<String>,
    /// The email and password to sign in with; `None` signs in on Amazon's
    /// own page.
    pub credentials: Option<Credentials>,
}

/// The Amazon email and password of a [`SubmittedLogin`]. It has no `Debug`,
/// so it cannot reach a log line.
pub struct Credentials {
    /// The email or phone number, trimmed; may be empty.
    pub email: String,
    /// The password exactly as typed; may be empty.
    pub password: String,
}

impl SubmittedLogin {
    /// Reads a URL-encoded form body. A field sent twice counts as its last
    /// value, and unknown fields are ignored.
    ///
    /// # Arguments
    ///
    /// * `body` - The request body.
    /// * `defaults` - What the fields the form leaves out stand for.
    ///   Credentials are read only when it is `embedded`.
    pub fn read(body: &[u8], defaults: &LoginDefaults) -> Self {
        // Checkboxes are absent when unchecked, so the submitted form is the
        // source of truth (the CLI default only pre-checks the box). An
        // embedded page never shows the checkboxes, so their defaults stand.
        let mut read = Self {
            marketplace: defaults.country_code.clone().unwrap_or_default(),
            device: defaults.device,
            username: defaults.embedded && defaults.username,
            plain: defaults.embedded && defaults.plain,
            restart: false,
            name: defaults.name.clone(),
            marketplaces: defaults.marketplaces.clone(),
            default_marketplaces: defaults.default_marketplaces.clone(),
            credentials: None,
        };
        let mut other = false;
        let mut email = None;
        let mut password = String::new();
        let trimmed_opt = |value: std::borrow::Cow<'_, str>| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        for (key, value) in url::form_urlencoded::parse(body) {
            match key.as_ref() {
                "marketplace" => read.marketplace = value.into_owned(),
                "device" => read.device = value.parse().unwrap_or(read.device),
                "username" => read.username = true,
                "plain" => read.plain = true,
                "restart" => read.restart = true,
                "name" => read.name = trimmed_opt(value),
                "marketplaces" => read.marketplaces = trimmed_opt(value),
                "default_marketplaces" => read.default_marketplaces = trimmed_opt(value),
                "email" => email = Some(value.trim().to_owned()),
                "password" => password = value.into_owned(),
                "other" => other = true,
                _ => {}
            }
        }
        // A form without the credential fields, or its second button, signs
        // in on Amazon's own page.
        read.credentials = email
            .filter(|_| defaults.embedded && !other)
            .map(|email| Credentials { email, password });
        read
    }
}

/// Amazon's sign-in form, filled with the email and, where the page asks
/// for it, the password.
pub struct CredentialForm {
    /// The form's submit address as written, possibly relative.
    pub action: String,
    /// Every field to submit.
    pub inputs: BTreeMap<String, String>,
    /// Whether the password is among them.
    pub asks_password: bool,
}

impl CredentialForm {
    /// Fills the sign-in form of `html`.
    ///
    /// # Arguments
    ///
    /// * `html` - The page as Amazon sent it.
    /// * `first` - Whether this is the first page, which may ask for the
    ///   email alone.
    /// * `credentials` - The email and password to fill in.
    /// * `metadata` - The `metadata1` value Amazon's script would send.
    ///
    /// # Returns
    ///
    /// `None` when the page is a challenge or has no form to fill.
    pub fn fill(
        html: &str,
        first: bool,
        credentials: &Credentials,
        metadata: &str,
    ) -> Option<Self> {
        let page = Page::parse(html);
        if Challenge::detect(&page).is_some() {
            return None;
        }
        let form = page.form(None)?;
        let mut inputs = form.inputs;
        if !(inputs.contains_key("password") || first && inputs.contains_key("email")) {
            return None;
        }
        // The email page has a password field too, for password managers.
        let holds = |name: &str, value: &str| {
            inputs
                .get(name)
                .is_some_and(|held| held.eq_ignore_ascii_case(value))
        };
        let asks_password = inputs.contains_key("password")
            && !(first
                && (holds("appAction", "SIGNIN_PWD_COLLECT")
                    || holds("subPageType", "SignInClaimCollect")));
        inputs.insert("email".to_owned(), credentials.email.clone());
        inputs.insert("metadata1".to_owned(), metadata.to_owned());
        if asks_password {
            inputs.insert("password".to_owned(), credentials.password.clone());
        } else {
            inputs.remove("password");
        }
        Some(Self {
            action: form.action,
            inputs,
            asks_password,
        })
    }
}

/// Where an email and password led.
pub enum SignedIn {
    /// Signed in: the authorization code.
    Code(String),
    /// Amazon wants something only the person can answer (a one-time code, a
    /// puzzle, an approval), on this page.
    Page {
        /// The page's address.
        url: Url,
        /// Its HTML as Amazon sent it.
        html: String,
    },
    /// Amazon refused, with its own message.
    Refused(String),
}

impl SignedIn {
    /// Reads the page a submit led to.
    ///
    /// # Arguments
    ///
    /// * `url` - The page's address after redirects.
    /// * `html` - Its HTML.
    pub fn read(url: Url, html: String) -> Self {
        if let Some(code) = auth_code(&url) {
            return Self::Code(code);
        }
        let refused = {
            let page = Page::parse(&html);
            // A challenge page may carry a message too; the browser shows
            // both on Amazon's page.
            match Challenge::detect(&page) {
                Some(_) => None,
                None => page.error_message(),
            }
        };
        match refused {
            Some(message) => Self::Refused(message),
            None => Self::Page { url, html },
        }
    }
}
