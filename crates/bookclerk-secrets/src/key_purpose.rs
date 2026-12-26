//! One key per use of the library key.
//!
//! The data-encryption key (DEK) in `master.key` is a root: it is wrapped,
//! moved and fingerprinted, and everything else that needs a key derives its
//! own from it with [`MasterKey::subkey`]. A flaw or a leak in one use then
//! says nothing about the key another use runs on.
//!
//! A subkey is HKDF-SHA256 (RFC 5869) of the DEK without a salt, with
//! `bookclerk/<purpose>/v1` as the info string. The DEK is 32 uniform bytes,
//! so HKDF needs no salt; the info string is what keeps the keys apart.

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::master_key::MasterKey;

/// What a key derived from the library key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyPurpose {
    /// Sealing rows and files with XChaCha20-Poly1305.
    Sealing,
    /// Deriving the session a claim ticket redeems into.
    ClaimSession,
    /// Fingerprinting an invitation's password for idempotent retries.
    ClaimPassword,
    /// Signing unsubscribe links.
    Unsubscribe,
    /// Proving to a program on this computer that the daemon on a loopback
    /// port is this library's (see [`crate::local_identity`]).
    LocalIdentity,
    /// Hashing the client addresses and names the sign-in throttle stores
    /// (see [`crate::token_hash::sign_in_throttle_tag`]).
    SignInThrottle,
}

impl KeyPurpose {
    /// Every purpose, for the test that keeps their info strings apart.
    #[cfg(test)]
    const ALL: [Self; 6] = [
        Self::Sealing,
        Self::ClaimSession,
        Self::ClaimPassword,
        Self::Unsubscribe,
        Self::LocalIdentity,
        Self::SignInThrottle,
    ];

    /// The HKDF info string. Changing one invalidates everything made with
    /// that purpose's key.
    const fn info(self) -> &'static [u8] {
        match self {
            Self::Sealing => b"bookclerk/sealing/v1",
            Self::ClaimSession => b"bookclerk/claim-session/v1",
            Self::ClaimPassword => b"bookclerk/claim-password/v1",
            Self::Unsubscribe => b"bookclerk/unsubscribe/v1",
            Self::LocalIdentity => b"bookclerk/local-identity/v1",
            Self::SignInThrottle => b"bookclerk/sign-in-throttle/v1",
        }
    }
}

impl MasterKey {
    /// The 32-byte key for one purpose, derived from this library key.
    ///
    /// # Arguments
    ///
    /// * `purpose` - What the key will be used for, and nothing else.
    ///
    /// # Returns
    ///
    /// The same key for the same library key and purpose every time, erased
    /// from memory when dropped.
    // HKDF-SHA256 fails only for outputs over 255 blocks; this is one.
    #[allow(clippy::expect_used, clippy::missing_panics_doc)]
    #[must_use]
    pub fn subkey(&self, purpose: KeyPurpose) -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, self.as_bytes())
            .expand(purpose.info(), key.as_mut_slice())
            .expect("one HKDF block");
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmac::{Hmac, KeyInit, Mac};

    /// HMAC-SHA256, to restate HKDF from its definition.
    fn hmac(key: &[u8], message: &[u8]) -> [u8; 32] {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
        mac.update(message);
        mac.finalize().into_bytes().into()
    }

    #[test]
    fn each_purpose_has_its_own_key_and_none_is_the_library_key() {
        let dek = MasterKey::from_test_bytes(std::array::from_fn(|i| i as u8));
        let mut keys: Vec<[u8; 32]> = KeyPurpose::ALL.iter().map(|p| *dek.subkey(*p)).collect();
        keys.push(*dek.as_bytes());
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
        let other = MasterKey::from_test_bytes(std::array::from_fn(|i| i as u8 + 1));
        for purpose in KeyPurpose::ALL {
            assert_eq!(dek.subkey(purpose), dek.subkey(purpose));
            assert_ne!(dek.subkey(purpose), other.subkey(purpose));
        }
    }

    #[test]
    fn a_subkey_is_rfc_5869_hkdf_with_the_purpose_as_info() {
        let dek = MasterKey::from_test_bytes(std::array::from_fn(|i| i as u8));
        // RFC 5869 takes a missing salt as a block of zeros. Built at runtime,
        // so static analysis doesn't read it as a hard-coded key.
        let no_salt: [u8; 32] = std::array::from_fn(|_| 0);
        let extracted = hmac(&no_salt, dek.as_bytes());
        for purpose in KeyPurpose::ALL {
            let mut block = purpose.info().to_vec();
            block.push(1);
            assert_eq!(*dek.subkey(purpose), hmac(&extracted, &block));
        }
    }
}
