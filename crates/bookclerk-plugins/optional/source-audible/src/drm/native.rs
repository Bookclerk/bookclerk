//! Native Rust Adrm / CENC decrypt entry points (no aaxclean-cli).

use std::fs::File;
use std::path::Path;

use bookclerk_mp4::{
    parse_mp4, remux_progressive, AudioTrack, RemuxOptions, SampleEntryKind, TrimRange,
};

use super::crypto::parse_aes128_hex;
use super::decrypt::{Decryptor, SampleCipher};
use super::error::{DrmError, Result};
use super::mp4::{decrypt_dash_cenc, looks_like_dash};
use super::mp4::{
    find_stbl_in_trak, parse_tenc_from_enca_entry, progressive_sample_ivs,
    sample_entry_end_from_type_offset,
};
use super::paths::validated_fs_path;
use super::DecryptOutcome;

/// Decrypt into a DRM-free faststart M4B, trimming the requested window as the
/// samples stream past.
fn decrypt_to_m4b(
    input: &Path,
    output: &Path,
    cipher: SampleCipher,
    trim: Option<TrimRange>,
) -> Result<()> {
    let mut decryptor = Decryptor::new(cipher);
    remux_progressive(input, output, &RemuxOptions { trim }, &mut decryptor)?;
    Ok(())
}

/// Native Adrm aaxc decrypt (+ optional brand trim) to a DRM-free M4B.
pub fn decrypt_adrm_native(
    input: &Path,
    output: &Path,
    audible_key_hex: &str,
    audible_iv_hex: &str,
    trim: Option<TrimRange>,
) -> Result<DecryptOutcome> {
    let input = validated_fs_path(input)?;
    if !input.exists() {
        return Err(DrmError::InputMissing(input));
    }
    let output = validated_fs_path(output)?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let key = parse_aes128_hex(audible_key_hex)?;
    let iv = parse_aes128_hex(audible_iv_hex)?;

    // Validate the input looks like an Adrm / aaxc file when possible.
    match parse_mp4(&input) {
        Ok(mp4) => match mp4.audio.sample_entry_kind {
            SampleEntryKind::Aavd | SampleEntryKind::Mp4a => {}
            SampleEntryKind::Enca => {
                return Err(DrmError::Native(
                    "file looks like CENC (enca); use decrypt_cenc_native / decrypt_cenc".into(),
                ));
            }
            SampleEntryKind::Other(kind) => {
                tracing::warn!(
                    sample_entry = %kind,
                    "unexpected audio sample entry; attempting Adrm decrypt anyway"
                );
            }
        },
        Err(err) => {
            tracing::warn!(error = %err, "MP4 pre-parse failed; attempting Adrm decrypt anyway");
        }
    }

    tracing::info!(
        input = %input.display(),
        output = %output.display(),
        trim = trim.is_some(),
        "native Adrm aaxc decrypt"
    );

    decrypt_to_m4b(&input, &output, SampleCipher::Adrm { key, iv }, trim)?;

    if !output.exists() {
        return Err(DrmError::OutputMissing(output));
    }
    Ok(DecryptOutcome { output })
}

/// Native CENC decrypt for Audible Widevine media (and compatible CENC files).
///
/// Audible’s acquire path downloads a DASH **fragmented** CENC MP4 (`moof`/`senc`).
/// Progressive `enca` (constant_IV / `saiz`+`saio`) is supported as a general CENC
/// fallback when the input is not fragmented DASH.
pub fn decrypt_cenc_native(
    input: &Path,
    output: &Path,
    kid_hex: &str,
    key_hex: &str,
    trim: Option<TrimRange>,
) -> Result<DecryptOutcome> {
    let input = validated_fs_path(input)?;
    if !input.exists() {
        return Err(DrmError::InputMissing(input.clone()));
    }
    let output = validated_fs_path(output)?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if looks_like_dash(&input).unwrap_or(false) {
        return decrypt_dash_cenc(&input, &output, kid_hex, key_hex, trim);
    }

    let mp4 = parse_mp4(&input).map_err(|err| {
        DrmError::Native(format!(
            "native CENC requires a progressive MP4 or DASH fragment ({err})"
        ))
    })?;

    if !matches!(
        mp4.audio.sample_entry_kind,
        SampleEntryKind::Enca | SampleEntryKind::Mp4a
    ) {
        return Err(DrmError::Native(format!(
            "unsupported CENC sample entry {:?}",
            mp4.audio.sample_entry_kind
        )));
    }

    let key = parse_aes128_hex(key_hex)?;
    let want_kid = parse_aes128_hex(kid_hex)?;

    // The remux keeps every audio track, so each gets its own cipher: a clear
    // track is copied, and a protected one is decrypted with its own `tenc`.
    let mut file = File::open(&input)?;
    let mut ciphers = Vec::with_capacity(1 + mp4.more_audio.len());
    for (position, track) in std::iter::once(&mp4.audio)
        .chain(&mp4.more_audio)
        .enumerate()
    {
        let cipher = match track.sample_entry_kind {
            SampleEntryKind::Enca => track_cipher(&mut file, track, key, want_kid, kid_hex)?,
            SampleEntryKind::Aavd => {
                return Err(DrmError::Native(format!(
                    "audio track {position} is Adrm (aavd) inside a CENC file"
                )));
            }
            // Nothing to decrypt; a clear track of another codec is copied.
            SampleEntryKind::Mp4a | SampleEntryKind::Other(_) => SampleCipher::Clear,
        };
        ciphers.push(cipher);
    }
    drop(file);

    tracing::info!(
        input = %input.display(),
        output = %output.display(),
        samples = mp4.audio.samples.len(),
        tracks = ciphers.len(),
        trim = trim.is_some(),
        "native progressive enca CENC decrypt"
    );

    let mut decryptor = Decryptor::per_track(ciphers);
    remux_progressive(&input, &output, &RemuxOptions { trim }, &mut decryptor)?;

    finish_cenc_output(&output)
}

/// The cipher of one protected (`enca`) audio track: its `tenc` must name
/// the key the caller holds.
///
/// # Arguments
///
/// * `file` - The open input.
/// * `track` - The track.
/// * `key` - The AES-128 content key.
/// * `want_kid` - The key id `key` is for.
/// * `kid_hex` - The same key id as the caller gave it, for the error.
///
/// # Errors
///
/// A track under another key id, or a `tenc` or IV table that does not parse.
fn track_cipher(
    file: &mut File,
    track: &AudioTrack,
    key: [u8; 16],
    want_kid: [u8; 16],
    kid_hex: &str,
) -> Result<SampleCipher> {
    let entry_end = sample_entry_end_from_type_offset(file, track.sample_entry_type_offset)?;
    let tenc = parse_tenc_from_enca_entry(file, track.sample_entry_type_offset, entry_end)?;
    if tenc.kid != want_kid {
        return Err(DrmError::Native(format!(
            "progressive enca tenc KID {} does not match requested {}",
            hex::encode(tenc.kid),
            kid_hex.to_ascii_lowercase()
        )));
    }
    let stbl = find_stbl_in_trak(file, &track.trak)?;
    let ivs = progressive_sample_ivs(file, &stbl, &tenc, track.samples.len())?;
    if tenc.per_sample_iv_size == 0 {
        let iv = ivs.first().copied().ok_or_else(|| {
            DrmError::Mp4("progressive enca constant_IV produced no sample IVs".into())
        })?;
        Ok(SampleCipher::CencConstantIv { key, iv })
    } else {
        Ok(SampleCipher::CencSampleIvs { key, ivs })
    }
}

/// Confirms the decrypted M4B exists and returns its path; missing output fails closed.
fn finish_cenc_output(output: &Path) -> Result<DecryptOutcome> {
    let output = validated_fs_path(output)?;
    if !output.exists() {
        return Err(DrmError::OutputMissing(output.clone()));
    }
    Ok(DecryptOutcome { output })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, SeekFrom};

    use bookclerk_mp4::fixture::ProgressiveFixture;

    use super::*;

    /// A per-test AES-128 key and IV, drawn at random so no test carries a
    /// fixed key: the decrypt round trip must hold for any key.
    #[derive(Clone, Copy)]
    struct TestKey {
        /// The 16-byte AES key.
        key: [u8; 16],
        /// The 16-byte CBC initialization vector.
        iv: [u8; 16],
    }

    impl TestKey {
        /// Draws a fresh key and IV from the thread's random generator.
        fn random() -> Self {
            Self {
                key: rand::random(),
                iv: rand::random(),
            }
        }

        /// The key as the hex string `decrypt_adrm_native` takes.
        fn key_hex(self) -> String {
            hex::encode(self.key)
        }

        /// The IV as the hex string `decrypt_adrm_native` takes.
        fn iv_hex(self) -> String {
            hex::encode(self.iv)
        }
    }

    /// Encrypt like an aaxc: AES-128-CBC over whole blocks, tail left clear.
    fn encrypt_adrm(secret: TestKey, plain: &[u8]) -> Vec<u8> {
        use cbc::cipher::{block_padding::NoPadding, BlockModeEncrypt, KeyIvInit};
        type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

        let mut out = plain.to_vec();
        let whole = out.len() & !0x0f;
        Aes128CbcEnc::new(&secret.key.into(), &secret.iv.into())
            .encrypt_padded::<NoPadding>(&mut out[..whole], whole)
            .expect("whole blocks");
        out
    }

    fn payloads(path: &Path) -> Vec<Vec<u8>> {
        let mp4 = parse_mp4(path).expect("parse output");
        let mut file = File::open(path).expect("open output");
        mp4.audio
            .samples
            .iter()
            .map(|sample| {
                let mut buf = vec![0u8; sample.size as usize];
                file.seek(SeekFrom::Start(sample.offset)).expect("seek");
                file.read_exact(&mut buf).expect("read");
                buf
            })
            .collect()
    }

    /// An `aavd` file whose payloads are the encrypted form of `plain`.
    fn encrypted_fixture(secret: TestKey, plain: &[Vec<u8>]) -> ProgressiveFixture {
        ProgressiveFixture {
            timescale: 1000,
            sample_duration: 100,
            ..ProgressiveFixture::default()
        }
        .with_sample_entry(b"aavd")
        .with_samples(plain.iter().map(|s| encrypt_adrm(secret, s)).collect())
    }

    fn plain_samples(count: usize) -> Vec<Vec<u8>> {
        ProgressiveFixture::with_generated_samples(count).samples
    }

    #[test]
    fn an_aaxc_file_decrypts_to_a_clear_m4b() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.aaxc");
        let output = dir.path().join("book.m4b");

        let secret = TestKey::random();
        let plain = plain_samples(12);
        encrypted_fixture(secret, &plain).write(&input).unwrap();
        assert_ne!(
            payloads(&input),
            plain,
            "the fixture must actually be encrypted"
        );

        let outcome =
            decrypt_adrm_native(&input, &output, &secret.key_hex(), &secret.iv_hex(), None)
                .expect("decrypt");
        assert_eq!(outcome.output, output);

        assert_eq!(payloads(&output), plain);
        assert_eq!(
            parse_mp4(&output).unwrap().audio.sample_entry_kind,
            SampleEntryKind::Mp4a,
            "output must no longer claim to be Adrm"
        );
    }

    /// A second language in the download comes out decrypted too, after the
    /// first, rather than being dropped.
    #[test]
    fn every_audio_track_of_an_aaxc_file_is_decrypted_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.aaxc");
        let output = dir.path().join("book.m4b");

        let secret = TestKey::random();
        let plain = plain_samples(6);
        let second: Vec<Vec<u8>> = (0..6u8).map(|i| vec![i; 40]).collect();
        encrypted_fixture(secret, &plain)
            .with_more_audio(second.iter().map(|s| encrypt_adrm(secret, s)).collect())
            .write(&input)
            .unwrap();

        decrypt_adrm_native(&input, &output, &secret.key_hex(), &secret.iv_hex(), None)
            .expect("decrypt");

        assert_eq!(payloads(&output), plain);
        let mp4 = parse_mp4(&output).unwrap();
        assert_eq!(mp4.more_audio.len(), 1);
        assert_eq!(mp4.more_audio[0].sample_entry_kind, SampleEntryKind::Mp4a);
        let mut file = File::open(&output).unwrap();
        let read: Vec<Vec<u8>> = mp4.more_audio[0]
            .samples
            .iter()
            .map(|sample| {
                let mut buf = vec![0u8; sample.size as usize];
                file.seek(SeekFrom::Start(sample.offset)).unwrap();
                file.read_exact(&mut buf).unwrap();
                buf
            })
            .collect();
        assert_eq!(read, second);
    }

    #[test]
    fn a_brand_trim_is_applied_during_the_decrypt_pass() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.aaxc");
        let output = dir.path().join("book.m4b");

        // 100 ms per sample: drop the first 300 ms and everything past 900 ms.
        let secret = TestKey::random();
        let plain = plain_samples(12);
        encrypted_fixture(secret, &plain).write(&input).unwrap();

        decrypt_adrm_native(
            &input,
            &output,
            &secret.key_hex(),
            &secret.iv_hex(),
            Some(TrimRange {
                start_ms: 300,
                end_ms: Some(900),
            }),
        )
        .expect("decrypt");

        assert_eq!(payloads(&output), plain[3..9]);
    }

    #[test]
    fn a_cenc_file_is_not_decrypted_as_adrm() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.mp4");
        ProgressiveFixture::with_generated_samples(4)
            .with_sample_entry(b"enca")
            .write(&input)
            .unwrap();

        let secret = TestKey::random();
        let err = decrypt_adrm_native(
            &input,
            &dir.path().join("out.m4b"),
            &secret.key_hex(),
            &secret.iv_hex(),
            None,
        )
        .expect_err("enca must be refused");
        assert!(matches!(err, DrmError::Native(_)), "{err}");
    }

    /// A clear MP4 handed to the CENC path keeps every audio track as it is.
    #[test]
    fn a_clear_file_through_the_cenc_path_keeps_every_track_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.mp4");
        let output = dir.path().join("book.m4b");
        let plain = plain_samples(4);
        let second: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; 24]).collect();
        ProgressiveFixture::default()
            .with_samples(plain.clone())
            .with_more_audio(second)
            .write(&input)
            .unwrap();

        let secret = TestKey::random();
        decrypt_cenc_native(&input, &output, &secret.iv_hex(), &secret.key_hex(), None)
            .expect("copy");

        assert_eq!(payloads(&output), plain);
        assert_eq!(parse_mp4(&output).unwrap().more_audio.len(), 1);
    }

    /// A protected track whose sample entry carries no `tenc` cannot be
    /// decrypted, so the file is refused rather than copied out as clear.
    #[test]
    fn a_cenc_track_without_its_tenc_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.mp4");
        let output = dir.path().join("book.m4b");
        ProgressiveFixture::with_generated_samples(4)
            .with_sample_entry(b"enca")
            .with_more_audio(vec![vec![1; 16]; 4])
            .write(&input)
            .unwrap();

        let secret = TestKey::random();
        decrypt_cenc_native(&input, &output, &secret.iv_hex(), &secret.key_hex(), None)
            .expect_err("no tenc, no decrypt");
        assert!(!output.exists(), "nothing is written");
    }
}
