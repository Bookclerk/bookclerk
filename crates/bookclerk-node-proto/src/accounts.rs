//! Store accounts that follow their person to a branch ("Accounts on every
//! instance" in the library catalog network ADR).
//!
//! When a library's user lets a new branch join and ticks "Bring my store
//! connections to this branch", the library seals that user's own store
//! accounts, with their secrets, to the joining node's box key and returns
//! them in the redeem answer ([`crate::OAuthEnrollAnswer::accounts`]). Only
//! accounts linked to the signing-in user travel, never another member's,
//! and only those whose storefront declares `credentials = "shareable"`.
//!
//! The box is bound to the library id and the node id it minted
//! ([`account_bundle_aad`]), so it cannot be replayed into another join.
//! The branch opens it with [`open_account_bundle`], which runs
//! [`parse_account_bundle`]: a sans-IO check over the opened bytes that
//! the `node_account_bundle` fuzz target drives too. A bundle that names
//! other ids, breaks a size limit, repeats an account or a secret, or
//! carries an empty or oversized value is refused whole.
//!
//! Secret values are [`SecretValue`]s: zeroized on drop and redacted in
//! `Debug`.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::keys::PUBLIC_KEY_LEN;
use crate::sealed::{open, seal, SealError, SecretValue};

/// Version of an [`AccountBundle`].
pub const ACCOUNT_BUNDLE_VERSION: u32 = 1;

/// Domain tag that starts the associated data of an account bundle.
pub const ACCOUNT_BUNDLE_AAD_DOMAIN: &[u8] = b"bookclerk-node.v1 account-bundle";

/// Domain tag that starts the associated data of an account offer: a
/// branch's [`AccountBundle`] sent up to its library
/// ([`crate::Body::AccountsAdd`]). A distinct tag keeps a bundle sealed in
/// one direction from opening as the other.
pub const ACCOUNT_OFFER_AAD_DOMAIN: &[u8] = b"bookclerk-node.v1 account-offer";

/// Domain of the associated data a library's own sign-in is sealed with
/// when it answers a keeper's first push with
/// [`crate::KeeperOutcome::Reconcile`] ([`seal_account_reconcile`]), so it
/// never opens as a joining bundle or an offer.
pub const ACCOUNT_RECONCILE_AAD_DOMAIN: &[u8] = b"bookclerk-node.v1 account-reconcile";

/// Most accounts one bundle carries.
pub const MAX_BUNDLE_ACCOUNTS: usize = 64;

/// Most secrets one carried account holds.
pub const MAX_ACCOUNT_SECRETS: usize = 16;

/// Largest secret value carried, in bytes.
pub const MAX_CARRIED_SECRET_BYTES: usize = 64 * 1024;

/// Largest opened bundle accepted, in bytes. A bundle at every limit above
/// would be far larger; this keeps the redeem answer small.
pub const MAX_ACCOUNT_BUNDLE_BYTES: usize = 512 * 1024;

/// Longest plugin key carried, in bytes.
pub const MAX_CARRIED_PLUGIN_KEY_BYTES: usize = 256;

/// Longest store account id carried, in bytes.
pub const MAX_CARRIED_ACCOUNT_ID_BYTES: usize = 256;

/// Longest source alias, marketplace, secret kind or label carried, in
/// bytes.
pub const MAX_CARRIED_FIELD_BYTES: usize = 128;

/// Most accounts one [`crate::Body::AccountsRefreshWanted`] names.
pub const MAX_REFRESH_WANTED: usize = 256;

/// Names one store account without its secrets, as a library asks its
/// keeper branch to refresh it ([`crate::Body::AccountsRefreshWanted`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptAccountRef {
    /// Provenance-qualified plugin key of the storefront, at most
    /// [`MAX_CARRIED_PLUGIN_KEY_BYTES`].
    pub plugin_key: String,
    /// Store account id, at most [`MAX_CARRIED_ACCOUNT_ID_BYTES`].
    pub account_id: String,
}

/// Why a list of accounts to refresh is refused, or `None` when it holds:
/// at most [`MAX_REFRESH_WANTED`] entries, each with a non-empty plugin key
/// and account id within their carried bounds and free of control
/// characters, and no account named twice.
#[must_use]
pub fn refresh_wanted_problem(accounts: &[KeptAccountRef]) -> Option<&'static str> {
    if accounts.len() > MAX_REFRESH_WANTED {
        return Some("too_many_accounts");
    }
    let field_ok = |value: &str, max: usize| {
        !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
    };
    let mut seen = std::collections::BTreeSet::new();
    for account in accounts {
        if !field_ok(&account.plugin_key, MAX_CARRIED_PLUGIN_KEY_BYTES)
            || !field_ok(&account.account_id, MAX_CARRIED_ACCOUNT_ID_BYTES)
        {
            return Some("bad_account");
        }
        if !seen.insert(account) {
            return Some("duplicate_account");
        }
    }
    None
}

/// The store accounts a library hands a joining branch, for one person.
/// `Debug` prints no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountBundle {
    /// [`ACCOUNT_BUNDLE_VERSION`].
    pub v: u32,
    /// The library id.
    pub library_id: String,
    /// The node id the library minted for the branch.
    pub node_id: String,
    /// The person's accounts, each with its secrets.
    pub accounts: Vec<CarriedAccount>,
}

/// One store account in an [`AccountBundle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedAccount {
    /// Provenance-qualified plugin key of the storefront that owns the
    /// account.
    pub plugin_key: String,
    /// Store account id, unique within its plugin key.
    pub account_id: String,
    /// Display alias of the storefront (`libro`, `chirp`, ...).
    pub source: String,
    /// Store marketplace or locale code (`us`, `uk`, ...).
    pub marketplace: String,
    /// The account's display label, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The account's sealed secrets, unsealed for the box.
    pub secrets: Vec<CarriedSecret>,
}

/// One secret of a [`CarriedAccount`]: an `encrypted_secrets` row of the
/// account, by kind and name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedSecret {
    /// Secret kind (`source_auth`, ...).
    pub kind: String,
    /// Logical secret name within the account.
    pub name: String,
    /// The secret bytes.
    pub value: SecretValue,
}

/// Associated data of the account bundle for `node_id` of `library_id`:
/// the domain tag, then each field as a 4-byte big-endian length and its
/// bytes.
#[must_use]
pub fn account_bundle_aad(library_id: &str, node_id: &str) -> Vec<u8> {
    bound_aad(ACCOUNT_BUNDLE_AAD_DOMAIN, library_id, node_id)
}

/// Associated data of an account offer from `node_id` to its library
/// `library_id`: [`ACCOUNT_OFFER_AAD_DOMAIN`], then the two ids as in
/// [`account_bundle_aad`].
#[must_use]
pub fn account_offer_aad(library_id: &str, node_id: &str) -> Vec<u8> {
    bound_aad(ACCOUNT_OFFER_AAD_DOMAIN, library_id, node_id)
}

/// Associated data of a library's sign-in answering a keeper's first push
/// from `node_id`: [`ACCOUNT_RECONCILE_AAD_DOMAIN`], then the two ids as in
/// [`account_bundle_aad`].
#[must_use]
pub fn account_reconcile_aad(library_id: &str, node_id: &str) -> Vec<u8> {
    bound_aad(ACCOUNT_RECONCILE_AAD_DOMAIN, library_id, node_id)
}

/// `domain`, then each id as a 4-byte big-endian length and its bytes.
fn bound_aad(domain: &[u8], library_id: &str, node_id: &str) -> Vec<u8> {
    let mut out = domain.to_vec();
    for field in [library_id.as_bytes(), node_id.as_bytes()] {
        out.extend_from_slice(&u32::try_from(field.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

/// True for a carried text field: 1 to `max` bytes, no control characters
/// and no surrounding whitespace.
fn is_field(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

/// Checks `bundle` against every rule [`parse_account_bundle`] applies.
///
/// # Errors
///
/// Returns [`SealError::Bundle`] for a wrong version or ids, too many
/// accounts or secrets, an empty or oversized field or value, a repeated
/// account, or a repeated secret within an account.
pub fn check_account_bundle(
    bundle: &AccountBundle,
    library_id: &str,
    node_id: &str,
) -> Result<(), SealError> {
    if bundle.v != ACCOUNT_BUNDLE_VERSION
        || bundle.library_id != library_id
        || bundle.node_id != node_id
        || bundle.accounts.len() > MAX_BUNDLE_ACCOUNTS
    {
        return Err(SealError::Bundle);
    }
    let mut seen = std::collections::BTreeSet::new();
    for account in &bundle.accounts {
        let fields_ok = is_field(&account.plugin_key, MAX_CARRIED_PLUGIN_KEY_BYTES)
            && is_field(&account.account_id, MAX_CARRIED_ACCOUNT_ID_BYTES)
            && is_field(&account.source, MAX_CARRIED_FIELD_BYTES)
            && is_field(&account.marketplace, MAX_CARRIED_FIELD_BYTES)
            && account
                .label
                .as_deref()
                .is_none_or(|label| is_field(label, MAX_CARRIED_FIELD_BYTES));
        if !fields_ok
            || account.secrets.len() > MAX_ACCOUNT_SECRETS
            || !seen.insert((account.plugin_key.as_str(), account.account_id.as_str()))
        {
            return Err(SealError::Bundle);
        }
        let mut names = std::collections::BTreeSet::new();
        for secret in &account.secrets {
            if !is_field(&secret.kind, MAX_CARRIED_FIELD_BYTES)
                || !is_field(&secret.name, MAX_CARRIED_ACCOUNT_ID_BYTES)
                || secret.value.is_empty()
                || secret.value.len() > MAX_CARRIED_SECRET_BYTES
                || !names.insert((secret.kind.as_str(), secret.name.as_str()))
            {
                return Err(SealError::Bundle);
            }
        }
    }
    Ok(())
}

/// Parses the opened bytes of an account bundle for `node_id` of
/// `library_id` and checks it ([`check_account_bundle`]). Sans-IO: the
/// branch runs it on what [`open`] returns, and the fuzz target runs it on
/// arbitrary bytes.
///
/// # Errors
///
/// Returns [`SealError::Bundle`] for bytes over
/// [`MAX_ACCOUNT_BUNDLE_BYTES`], bytes that are not a bundle, and a bundle
/// the check refuses.
pub fn parse_account_bundle(
    plaintext: &[u8],
    library_id: &str,
    node_id: &str,
) -> Result<AccountBundle, SealError> {
    if plaintext.len() > MAX_ACCOUNT_BUNDLE_BYTES {
        return Err(SealError::Bundle);
    }
    let bundle: AccountBundle = serde_json::from_slice(plaintext).map_err(|_| SealError::Bundle)?;
    check_account_bundle(&bundle, library_id, node_id)?;
    Ok(bundle)
}

/// Seals `bundle` to the joining node's box key `recipient`, as base64url
/// text for the redeem answer.
///
/// # Errors
///
/// Returns [`SealError::Key`] for an invalid recipient key and
/// [`SealError::Bundle`] for a bundle [`check_account_bundle`] refuses for
/// its own ids, or whose JSON is over [`MAX_ACCOUNT_BUNDLE_BYTES`].
pub fn seal_account_bundle(
    recipient: &[u8],
    ephemeral_secret: &[u8; PUBLIC_KEY_LEN],
    bundle: &AccountBundle,
) -> Result<String, SealError> {
    seal_bound(
        recipient,
        ephemeral_secret,
        bundle,
        &account_bundle_aad(&bundle.library_id, &bundle.node_id),
    )
}

/// Seals a branch's `bundle` to its library's owner box key `recipient`
/// ([`crate::Body::Welcome`]), for [`crate::Body::AccountsAdd`]. The box is
/// bound with [`account_offer_aad`], so a joining bundle never opens as an
/// offer, nor the other way round.
///
/// # Errors
///
/// As [`seal_account_bundle`].
pub fn seal_account_offer(
    recipient: &[u8],
    ephemeral_secret: &[u8; PUBLIC_KEY_LEN],
    bundle: &AccountBundle,
) -> Result<String, SealError> {
    seal_bound(
        recipient,
        ephemeral_secret,
        bundle,
        &account_offer_aad(&bundle.library_id, &bundle.node_id),
    )
}

/// Seals a library's own sign-in of one account (`bundle`) to the keeping
/// branch's box key `recipient`, for the `sealed` of an
/// [`crate::Body::AccountsUpdated`] with
/// [`crate::KeeperOutcome::Reconcile`]. Bound with
/// [`account_reconcile_aad`].
///
/// # Errors
///
/// As [`seal_account_bundle`].
pub fn seal_account_reconcile(
    recipient: &[u8],
    ephemeral_secret: &[u8; PUBLIC_KEY_LEN],
    bundle: &AccountBundle,
) -> Result<String, SealError> {
    seal_bound(
        recipient,
        ephemeral_secret,
        bundle,
        &account_reconcile_aad(&bundle.library_id, &bundle.node_id),
    )
}

/// Checks `bundle` against its own ids and its size, and seals it with
/// `aad`, as base64url text.
fn seal_bound(
    recipient: &[u8],
    ephemeral_secret: &[u8; PUBLIC_KEY_LEN],
    bundle: &AccountBundle,
    aad: &[u8],
) -> Result<String, SealError> {
    check_account_bundle(bundle, &bundle.library_id, &bundle.node_id)?;
    let plaintext = Zeroizing::new(serde_json::to_vec(bundle).map_err(|_| SealError::Bundle)?);
    if plaintext.len() > MAX_ACCOUNT_BUNDLE_BYTES {
        return Err(SealError::Bundle);
    }
    let sealed = seal(recipient, ephemeral_secret, aad, &plaintext)?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sealed))
}

/// Opens a bundle made by [`seal_account_bundle`] with the joining node's
/// box secret, for the library and node ids the redeem answered.
///
/// # Errors
///
/// Returns [`SealError::Open`] when the box was sealed to another key, for
/// another library or node, or was altered, and [`SealError::Bundle`] when
/// its content is refused by [`parse_account_bundle`].
pub fn open_account_bundle(
    recipient_secret: &[u8; PUBLIC_KEY_LEN],
    library_id: &str,
    node_id: &str,
    sealed: &str,
) -> Result<AccountBundle, SealError> {
    open_bound(
        recipient_secret,
        library_id,
        node_id,
        sealed,
        &account_bundle_aad(library_id, node_id),
    )
}

/// Opens an offer made by [`seal_account_offer`] with the library's owner
/// box secret, for the library id and the node id of the authenticated
/// connection it arrived on.
///
/// # Errors
///
/// As [`open_account_bundle`].
pub fn open_account_offer(
    recipient_secret: &[u8; PUBLIC_KEY_LEN],
    library_id: &str,
    node_id: &str,
    sealed: &str,
) -> Result<AccountBundle, SealError> {
    open_bound(
        recipient_secret,
        library_id,
        node_id,
        sealed,
        &account_offer_aad(library_id, node_id),
    )
}

/// Opens a library's sign-in made by [`seal_account_reconcile`] with the
/// branch's box secret, for the library it joined and its own node id.
///
/// # Errors
///
/// As [`open_account_bundle`].
pub fn open_account_reconcile(
    recipient_secret: &[u8; PUBLIC_KEY_LEN],
    library_id: &str,
    node_id: &str,
    sealed: &str,
) -> Result<AccountBundle, SealError> {
    open_bound(
        recipient_secret,
        library_id,
        node_id,
        sealed,
        &account_reconcile_aad(library_id, node_id),
    )
}

/// Decodes `sealed`, opens it with `aad` and parses the bundle for the
/// two ids.
fn open_bound(
    recipient_secret: &[u8; PUBLIC_KEY_LEN],
    library_id: &str,
    node_id: &str,
    sealed: &str,
    aad: &[u8],
) -> Result<AccountBundle, SealError> {
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(sealed.trim().as_bytes())
        .map_err(|_| SealError::Open)?;
    let plaintext = open(recipient_secret, aad, &raw)?;
    parse_account_bundle(&plaintext, library_id, node_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::box_public_key;

    /// A bundle for `node-1` of `library-1` with one account.
    fn bundle() -> AccountBundle {
        AccountBundle {
            v: ACCOUNT_BUNDLE_VERSION,
            library_id: "library-1".into(),
            node_id: "node-1".into(),
            accounts: vec![CarriedAccount {
                plugin_key: "platform:bookclerk/bookclerk-plugin-source-libro#libro".into(),
                account_id: "reader@example.com".into(),
                source: "libro".into(),
                marketplace: "us".into(),
                label: Some("Reader".into()),
                secrets: vec![CarriedSecret {
                    kind: "source_auth".into(),
                    name: "reader.libro".into(),
                    value: SecretValue::new(b"{\"token\":\"t\"}".to_vec()),
                }],
            }],
        }
    }

    /// A fixed recipient secret and its public key.
    fn recipient() -> ([u8; 32], Vec<u8>) {
        let secret = [7u8; 32];
        (secret, box_public_key(&secret).to_vec())
    }

    #[test]
    fn a_bundle_opens_only_for_its_library_and_node() {
        let (secret, public) = recipient();
        let sealed = seal_account_bundle(&public, &[9u8; 32], &bundle()).unwrap();
        assert_eq!(
            open_account_bundle(&secret, "library-1", "node-1", &sealed).unwrap(),
            bundle()
        );
        assert_eq!(
            open_account_bundle(&secret, "library-2", "node-1", &sealed),
            Err(SealError::Open)
        );
        assert_eq!(
            open_account_bundle(&secret, "library-1", "node-2", &sealed),
            Err(SealError::Open)
        );
        assert_eq!(
            open_account_bundle(&[8u8; 32], "library-1", "node-1", &sealed),
            Err(SealError::Open)
        );
    }

    #[test]
    fn an_offer_opens_only_as_an_offer_for_its_library_and_node() {
        let (secret, public) = recipient();
        let offer = seal_account_offer(&public, &[9u8; 32], &bundle()).unwrap();
        assert_eq!(
            open_account_offer(&secret, "library-1", "node-1", &offer).unwrap(),
            bundle()
        );
        assert_eq!(
            open_account_offer(&secret, "library-1", "node-2", &offer),
            Err(SealError::Open)
        );
        // Neither direction opens as the other.
        assert_eq!(
            open_account_bundle(&secret, "library-1", "node-1", &offer),
            Err(SealError::Open)
        );
        let joining = seal_account_bundle(&public, &[9u8; 32], &bundle()).unwrap();
        assert_eq!(
            open_account_offer(&secret, "library-1", "node-1", &joining),
            Err(SealError::Open)
        );
    }

    #[test]
    fn a_reconcile_answer_opens_only_as_one_for_its_library_and_node() {
        let (secret, public) = recipient();
        let answer = seal_account_reconcile(&public, &[9u8; 32], &bundle()).unwrap();
        assert_eq!(
            open_account_reconcile(&secret, "library-1", "node-1", &answer).unwrap(),
            bundle()
        );
        assert_eq!(
            open_account_reconcile(&secret, "library-2", "node-1", &answer),
            Err(SealError::Open)
        );
        // It opens as no other box, and no other box opens as it.
        assert_eq!(
            open_account_bundle(&secret, "library-1", "node-1", &answer),
            Err(SealError::Open)
        );
        assert_eq!(
            open_account_offer(&secret, "library-1", "node-1", &answer),
            Err(SealError::Open)
        );
        for other in [
            seal_account_bundle(&public, &[9u8; 32], &bundle()).unwrap(),
            seal_account_offer(&public, &[9u8; 32], &bundle()).unwrap(),
        ] {
            assert_eq!(
                open_account_reconcile(&secret, "library-1", "node-1", &other),
                Err(SealError::Open)
            );
        }
    }

    #[test]
    fn debug_never_prints_a_secret_value() {
        let shown = format!("{:?}", bundle());
        assert!(!shown.contains("token"), "{shown}");
        assert!(shown.contains("reader@example.com"), "{shown}");
    }

    #[test]
    fn the_check_refuses_every_broken_rule() {
        let refused = |edit: &dyn Fn(&mut AccountBundle)| {
            let mut b = bundle();
            edit(&mut b);
            check_account_bundle(&b, "library-1", "node-1")
        };
        assert_eq!(refused(&|_| {}), Ok(()));
        assert!(refused(&|b| b.v = 2).is_err());
        assert!(refused(&|b| b.node_id = "node-2".into()).is_err());
        assert!(refused(&|b| b.accounts[0].plugin_key = String::new()).is_err());
        assert!(refused(&|b| b.accounts[0].account_id = " padded".into()).is_err());
        assert!(refused(&|b| b.accounts[0].label = Some("a\u{7}b".into())).is_err());
        assert!(refused(&|b| b.accounts[0].source = "s".repeat(129)).is_err());
        assert!(refused(&|b| {
            let again = b.accounts[0].clone();
            b.accounts.push(again);
        })
        .is_err());
        assert!(refused(&|b| {
            let again = b.accounts[0].secrets[0].clone();
            b.accounts[0].secrets.push(again);
        })
        .is_err());
        assert!(
            refused(&|b| b.accounts[0].secrets[0].value = SecretValue::new(Vec::new())).is_err()
        );
        assert!(refused(&|b| {
            b.accounts[0].secrets[0].value =
                SecretValue::new(vec![1; MAX_CARRIED_SECRET_BYTES + 1]);
        })
        .is_err());
        assert!(refused(&|b| {
            let one = b.accounts[0].clone();
            b.accounts = (0..=MAX_BUNDLE_ACCOUNTS)
                .map(|n| CarriedAccount {
                    account_id: format!("a{n}"),
                    ..one.clone()
                })
                .collect();
        })
        .is_err());
    }

    #[test]
    fn parse_refuses_oversized_and_unknown_shapes() {
        assert_eq!(
            parse_account_bundle(&vec![b' '; MAX_ACCOUNT_BUNDLE_BYTES + 1], "c", "n"),
            Err(SealError::Bundle)
        );
        assert_eq!(
            parse_account_bundle(b"{\"v\":1}", "c", "n"),
            Err(SealError::Bundle)
        );
        let mut text = serde_json::to_value(bundle()).unwrap();
        text["extra"] = serde_json::json!(true);
        assert_eq!(
            parse_account_bundle(&serde_json::to_vec(&text).unwrap(), "library-1", "node-1"),
            Err(SealError::Bundle)
        );
    }

    #[test]
    fn a_refresh_list_holds_plain_distinct_accounts_within_bounds() {
        let account = |plugin_key: &str, account_id: &str| KeptAccountRef {
            plugin_key: plugin_key.into(),
            account_id: account_id.into(),
        };
        assert_eq!(refresh_wanted_problem(&[]), None);
        assert_eq!(
            refresh_wanted_problem(&[account("p", "a"), account("p", "b")]),
            None
        );
        assert_eq!(
            refresh_wanted_problem(&[account("p", "a"), account("p", "a")]),
            Some("duplicate_account")
        );
        for (case, bad) in [
            account("", "a"),
            account("p", ""),
            account("p", "a\u{7}"),
            account(&"p".repeat(MAX_CARRIED_PLUGIN_KEY_BYTES + 1), "a"),
            account("p", &"a".repeat(MAX_CARRIED_ACCOUNT_ID_BYTES + 1)),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                refresh_wanted_problem(std::slice::from_ref(&bad)),
                Some("bad_account"),
                "case {case}"
            );
        }
        let many: Vec<_> = (0..=MAX_REFRESH_WANTED)
            .map(|n| account("p", &n.to_string()))
            .collect();
        assert_eq!(refresh_wanted_problem(&many), Some("too_many_accounts"));
        assert_eq!(refresh_wanted_problem(&many[1..]), None);
    }

    #[test]
    fn sealing_refuses_a_bundle_the_check_refuses() {
        let (_, public) = recipient();
        let mut b = bundle();
        b.v = 0;
        assert_eq!(
            seal_account_bundle(&public, &[9u8; 32], &b),
            Err(SealError::Bundle)
        );
    }
}
