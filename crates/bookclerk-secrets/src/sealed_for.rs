//! What a sealed value belongs to, authenticated with its ciphertext.
//!
//! The library database is trusted less than `master.key`: with PostgreSQL
//! it is on another machine, and a jailed plugin drives it. Encryption alone
//! stops whoever can write it from reading a secret, but not from copying a
//! sealed value onto another row and letting the host open it there, for
//! example a store sign-in onto a plugin's own secret. [`SealedFor`] names
//! the one place a value belongs, and
//! [`seal_with_dek`](crate::master_key::seal_with_dek) passes it to the
//! cipher as associated data, so the copy does not open.
//!
//! It does not date a value: an older ciphertext put back on its own row
//! still opens there.

/// Starts the associated data of every value sealed with the DEK, so none
/// can be mistaken for another use of the same key.
const DOMAIN: &str = "bookclerk sealed-v2";

/// The one place a sealed value belongs. A value opens only when it is
/// unsealed for exactly what it was sealed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealedFor<'a> {
    /// A row of the `encrypted_secrets` table, by its unique key.
    SecretRow {
        /// Secret kind (`source_auth`, `operator_token`, …).
        kind: &'a str,
        /// Provider or plugin key; `None` for a NULL column.
        provider: Option<&'a str>,
        /// Ownership namespace (`integration`, `operator`, …).
        account_type: &'a str,
        /// Account, user or instance id; `None` for a NULL column.
        account_id: Option<&'a str>,
        /// Name within that identity.
        name: &'a str,
    },
    /// The URL token of one plugin webhook (`plugin_webhooks`).
    WebhookToken {
        /// The plugin instance the webhook belongs to.
        instance_id: &'a str,
        /// The webhook's name in the manifest.
        name: &'a str,
    },
    /// A patron's own notification address (`notify_destinations`).
    NotifyAddress {
        /// The destination row the address belongs to.
        destination_id: &'a str,
        /// The notifier instance the address was given for, so a changed
        /// row cannot hand it to another plugin.
        plugin_instance_id: &'a str,
        /// The patron who owns the address (`users.id`).
        user_id: i64,
    },
    /// The database plugin's own credential (`database.credential`). The
    /// sealed payload names the plugin.
    DatabaseCredential,
}

impl SealedFor<'_> {
    /// Encodes the identity as the cipher's associated data.
    ///
    /// Every field is preceded by its length (and an absent one is marked),
    /// so two identities never encode to the same bytes.
    ///
    /// # Returns
    ///
    /// The bytes to authenticate; they hold no secret.
    pub(crate) fn associated_data(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, Some(DOMAIN));
        match *self {
            Self::SecretRow {
                kind,
                provider,
                account_type,
                account_id,
                name,
            } => {
                put(&mut out, Some("encrypted_secrets"));
                put(&mut out, Some(kind));
                put(&mut out, provider);
                put(&mut out, Some(account_type));
                put(&mut out, account_id);
                put(&mut out, Some(name));
            }
            Self::WebhookToken { instance_id, name } => {
                put(&mut out, Some("plugin_webhooks"));
                put(&mut out, Some(instance_id));
                put(&mut out, Some(name));
            }
            Self::NotifyAddress {
                destination_id,
                plugin_instance_id,
                user_id,
            } => {
                put(&mut out, Some("notify_destinations"));
                put(&mut out, Some(destination_id));
                put(&mut out, Some(plugin_instance_id));
                put(&mut out, Some(&user_id.to_string()));
            }
            Self::DatabaseCredential => put(&mut out, Some("database.credential")),
        }
        out
    }
}

/// Appends one field: `0` when absent, else `1`, the length in bytes as a
/// big-endian `u64`, and the bytes.
fn put(out: &mut Vec<u8>, field: Option<&str>) {
    let Some(text) = field else {
        out.push(0);
        return;
    };
    out.push(1);
    // A `usize` always fits a `u64` on the targets Rust supports.
    out.extend_from_slice(&u64::try_from(text.len()).unwrap_or(u64::MAX).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A secret row of one kind with these identity columns.
    fn row<'a>(
        provider: Option<&'a str>,
        account_type: &'a str,
        account_id: Option<&'a str>,
        name: &'a str,
    ) -> SealedFor<'a> {
        SealedFor::SecretRow {
            kind: "k",
            provider,
            account_type,
            account_id,
            name,
        }
    }

    #[test]
    fn no_two_identities_share_associated_data() {
        let all = [
            row(None, "t", None, "n"),
            row(Some(""), "t", None, "n"),
            row(None, "t", Some(""), "n"),
            row(Some("p"), "t", Some("ab"), "c"),
            row(Some("p"), "t", Some("a"), "bc"),
            row(Some("pt"), "", Some("a"), "bc"),
            SealedFor::WebhookToken {
                instance_id: "ab",
                name: "c",
            },
            SealedFor::WebhookToken {
                instance_id: "a",
                name: "bc",
            },
            SealedFor::NotifyAddress {
                destination_id: "a",
                plugin_instance_id: "b",
                user_id: 1,
            },
            SealedFor::NotifyAddress {
                destination_id: "a",
                plugin_instance_id: "c",
                user_id: 1,
            },
            SealedFor::NotifyAddress {
                destination_id: "a",
                plugin_instance_id: "b",
                user_id: 2,
            },
            SealedFor::NotifyAddress {
                destination_id: "d",
                plugin_instance_id: "b",
                user_id: 1,
            },
            SealedFor::DatabaseCredential,
        ];
        let encoded: std::collections::BTreeSet<Vec<u8>> =
            all.iter().map(SealedFor::associated_data).collect();
        assert_eq!(encoded.len(), all.len());
    }

    /// The encoding is part of the stored format: changing it makes every
    /// sealed value unreadable.
    #[test]
    fn the_encoding_is_stable() {
        let mut expected = vec![1, 0, 0, 0, 0, 0, 0, 0, 19];
        expected.extend_from_slice(b"bookclerk sealed-v2");
        expected.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0, 19]);
        expected.extend_from_slice(b"database.credential");
        assert_eq!(SealedFor::DatabaseCredential.associated_data(), expected);
    }
}
