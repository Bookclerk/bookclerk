//! Apply a title's cipher to sample payloads while the shared remuxer copies them.
//!
//! [`bookclerk_mp4`] moves the bytes and rebuilds the tables; the key and the
//! cipher stay here, in the plugin process. Nothing in this file is reachable
//! from the host binaries.

use bookclerk_mp4::{Mp4Error, SampleTransform};

use super::crypto::{decrypt_aavd_sample_in_place, decrypt_cenc_sample_in_place};

/// The cipher a downloaded title's samples are under.
#[derive(Debug, Clone)]
pub enum SampleCipher {
    /// Audible Adrm AES-128-CBC, one IV for the whole track (from the voucher).
    Adrm {
        /// AES-128 key bytes from the Audible voucher.
        key: [u8; 16],
        /// CBC initialization vector for the whole track.
        iv: [u8; 16],
    },
    /// CENC AES-CTR, one IV for the whole track (`tenc` constant_IV).
    CencConstantIv {
        /// AES-128 key bytes for CENC decryption.
        key: [u8; 16],
        /// Constant CTR initialization vector for every sample.
        iv: [u8; 16],
    },
    /// CENC AES-CTR, one IV per sample in full track order (`saiz`/`saio`).
    CencSampleIvs {
        /// AES-128 key bytes for CENC decryption.
        key: [u8; 16],
        /// Per-sample CTR initialization vectors in full track order.
        ivs: Vec<[u8; 16]>,
    },
    /// Already clear — a plain `mp4a` track that only needs remuxing.
    Clear,
}

/// Decrypts payloads in place as [`bookclerk_mp4::remux_progressive`] streams them.
///
/// The remux keeps every audio track, so each track has a cipher: one shared
/// by all of them ([`Decryptor::new`]), or one each ([`Decryptor::per_track`]).
#[derive(Debug)]
pub struct Decryptor {
    /// The cipher of each audio track, by its position among the input's
    /// audio tracks; with [`Self::shared`], the one cipher of every track.
    ciphers: Vec<SampleCipher>,
    /// Whether `ciphers` holds one cipher that every track is under.
    shared: bool,
}

impl Decryptor {
    /// Wraps `cipher` for use as a [`SampleTransform`] during remux, for
    /// every audio track. A per-sample IV table describes one track, so
    /// [`SampleCipher::CencSampleIvs`] covers the first track only and a
    /// remux with another is refused.
    #[must_use]
    pub fn new(cipher: SampleCipher) -> Self {
        let shared = !matches!(cipher, SampleCipher::CencSampleIvs { .. });
        Self {
            ciphers: vec![cipher],
            shared,
        }
    }

    /// One cipher for each audio track, in the order of the input's audio
    /// tracks; a remux with a track past the end is refused.
    ///
    /// # Arguments
    ///
    /// * `ciphers` - Each track's cipher, the first track's first.
    #[must_use]
    pub fn per_track(ciphers: Vec<SampleCipher>) -> Self {
        Self {
            ciphers,
            shared: false,
        }
    }

    /// The cipher `track` is under.
    ///
    /// # Errors
    ///
    /// No cipher for `track`.
    fn cipher_mut(&mut self, track: usize) -> bookclerk_mp4::Result<&mut SampleCipher> {
        let at = if self.shared { 0 } else { track };
        self.ciphers.get_mut(at).ok_or_else(|| {
            Mp4Error::transform(format!("no cipher for audio track {track} of the file"))
        })
    }
}

impl SampleTransform for Decryptor {
    /// Narrow a per-sample IV table to the samples that survived the trim, so
    /// that afterwards an IV can be found by output position.
    fn retain(&mut self, track: usize, kept: &[usize]) -> bookclerk_mp4::Result<()> {
        let SampleCipher::CencSampleIvs { ivs, .. } = self.cipher_mut(track)? else {
            return Ok(());
        };
        if let Some(&missing) = kept.iter().find(|&&index| index >= ivs.len()) {
            return Err(Mp4Error::transform(format!(
                "CENC IV table has {} entries but the track has a sample {missing}",
                ivs.len()
            )));
        }
        *ivs = kept.iter().map(|&index| ivs[index]).collect();
        Ok(())
    }

    fn sample(
        &mut self,
        track: usize,
        index: usize,
        payload: &mut [u8],
    ) -> bookclerk_mp4::Result<()> {
        match self.cipher_mut(track)? {
            SampleCipher::Adrm { key, iv } => decrypt_aavd_sample_in_place(key, iv, payload),
            SampleCipher::CencConstantIv { key, iv } => {
                decrypt_cenc_sample_in_place(key, iv, payload);
            }
            SampleCipher::CencSampleIvs { key, ivs } => {
                let iv = ivs
                    .get(index)
                    .ok_or_else(|| Mp4Error::transform(format!("no CENC IV for sample {index}")))?;
                decrypt_cenc_sample_in_place(key, iv, payload);
            }
            SampleCipher::Clear => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ivs(count: usize) -> Vec<[u8; 16]> {
        (0..count).map(|i| [i as u8; 16]).collect()
    }

    #[test]
    fn a_trim_leaves_each_sample_with_its_own_iv() {
        let mut decryptor = Decryptor::new(SampleCipher::CencSampleIvs {
            key: [7u8; 16],
            ivs: ivs(10),
        });
        decryptor.retain(0, &[3, 4, 5]).unwrap();
        let SampleCipher::CencSampleIvs { ivs, .. } = &decryptor.ciphers[0] else {
            unreachable!()
        };
        assert_eq!(ivs, &[[3u8; 16], [4u8; 16], [5u8; 16]]);
    }

    #[test]
    fn a_short_iv_table_is_refused_before_any_payload_is_written() {
        let mut decryptor = Decryptor::new(SampleCipher::CencSampleIvs {
            key: [7u8; 16],
            ivs: ivs(2),
        });
        let err = decryptor.retain(0, &[0, 1, 2]).unwrap_err();
        assert!(matches!(err, Mp4Error::Transform(_)), "{err}");
    }

    #[test]
    fn an_iv_table_covers_only_the_track_it_was_read_from() {
        let mut decryptor = Decryptor::new(SampleCipher::CencSampleIvs {
            key: [7u8; 16],
            ivs: ivs(4),
        });
        decryptor.retain(0, &[0, 1]).unwrap();
        let err = decryptor.retain(1, &[0, 1]).unwrap_err();
        assert!(matches!(err, Mp4Error::Transform(_)), "{err}");
    }

    #[test]
    fn each_track_is_decrypted_under_its_own_cipher() {
        let mut decryptor = Decryptor::per_track(vec![
            SampleCipher::Clear,
            SampleCipher::CencSampleIvs {
                key: [7u8; 16],
                ivs: ivs(3),
            },
        ]);
        decryptor.retain(0, &[0, 1, 2]).unwrap();
        decryptor.retain(1, &[2]).unwrap();
        let mut payload = b"plain".to_vec();
        decryptor.sample(0, 2, &mut payload).unwrap();
        assert_eq!(payload, b"plain");
        let SampleCipher::CencSampleIvs { ivs, .. } = &decryptor.ciphers[1] else {
            unreachable!()
        };
        assert_eq!(ivs, &[[2u8; 16]]);
        let err = decryptor.retain(2, &[0]).unwrap_err();
        assert!(matches!(err, Mp4Error::Transform(_)), "{err}");
    }

    #[test]
    fn a_clear_track_is_copied_untouched() {
        let mut decryptor = Decryptor::new(SampleCipher::Clear);
        let mut payload = b"already plain".to_vec();
        decryptor.sample(0, 0, &mut payload).unwrap();
        assert_eq!(payload, b"already plain");
    }

    #[test]
    fn an_adrm_sample_round_trips_through_the_transform() {
        use cbc::cipher::{block_padding::NoPadding, BlockModeEncrypt, KeyIvInit};
        type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

        let key: [u8; 16] = std::array::from_fn(|i| 0x11u8.wrapping_add(i as u8));
        let iv: [u8; 16] = std::array::from_fn(|i| 0x22u8.wrapping_add(i as u8));
        let plain: Vec<u8> = (0..48u8).collect();
        let mut cipher_text = plain.clone();
        Aes128CbcEnc::new(&key.into(), &iv.into())
            .encrypt_padded::<NoPadding>(&mut cipher_text, plain.len())
            .unwrap();

        let mut decryptor = Decryptor::new(SampleCipher::Adrm { key, iv });
        decryptor.sample(0, 0, &mut cipher_text).unwrap();
        assert_eq!(cipher_text, plain);
    }
}
