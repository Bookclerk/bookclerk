//! Native Rust Adrm / CENC decrypt entry points (no aaxclean-cli).

use std::fs::File;
use std::path::Path;

use bookclerk_mp4::{
    parse_mp4, remux_progressive_in_place, AudioTrack, RemuxOptions, SampleEntryKind, TrimRange,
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
/// samples stream past. The input's file becomes the output, so scratch holds
/// one copy of the title.
fn decrypt_to_m4b(
    input: &Path,
    output: &Path,
    cipher: SampleCipher,
    trim: Option<TrimRange>,
) -> Result<()> {
    let mut decryptor = Decryptor::new(cipher);
    remux_progressive_in_place(
        input,
        output,
        &RemuxOptions { trim, track: None },
        &mut decryptor,
    )?;
    Ok(())
}

/// Native Adrm aaxc decrypt (+ optional brand trim) to a DRM-free M4B.
///
/// Every audio track is kept: one with the first track's sample entry is
/// decrypted under the given key, a clear `mp4a` track beside it is copied.
///
/// The download is used up: it is decrypted inside its own file, which then
/// takes the output's name, so scratch never holds the title twice. An input
/// refused before its samples move is left as it was; one whose decrypt fails
/// midway is deleted.
///
/// # Errors
///
/// A path that is refused, a key or IV that is not 16 bytes of hex, an input
/// that does not parse, a later track under protection the key does not
/// cover, or an I/O failure while writing `output`.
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

    // Validate the input looks like an Adrm / aaxc file when possible, and
    // pick each kept track's cipher: the remux keeps every audio track.
    let mut per_track = None;
    match parse_mp4(&input) {
        Ok(mp4) => {
            let primary = mp4.audio.sample_entry_kind;
            match primary {
                SampleEntryKind::Aavd | SampleEntryKind::Mp4a => {}
                SampleEntryKind::Enca => {
                    return Err(DrmError::Native(
                        "file looks like CENC (enca); use decrypt_cenc_native / decrypt_cenc"
                            .into(),
                    ));
                }
                SampleEntryKind::Other(kind) => {
                    tracing::warn!(
                        sample_entry = %kind,
                        "unexpected audio sample entry; attempting Adrm decrypt anyway"
                    );
                }
            }
            one_description(&mp4.audio, 0)?;
            let mut ciphers = vec![SampleCipher::Adrm { key, iv }];
            for (position, track) in mp4.more_audio.iter().enumerate() {
                one_description(track, position + 1)?;
                ciphers.push(adrm_track_cipher(
                    primary,
                    track.sample_entry_kind,
                    position + 1,
                    key,
                    iv,
                )?);
            }
            per_track = Some(ciphers);
        }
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

    match per_track {
        Some(ciphers) => {
            let mut decryptor = Decryptor::per_track(ciphers);
            remux_progressive_in_place(
                &input,
                &output,
                &RemuxOptions { trim, track: None },
                &mut decryptor,
            )?;
        }
        None => decrypt_to_m4b(&input, &output, SampleCipher::Adrm { key, iv }, trim)?,
    }

    if !output.exists() {
        return Err(DrmError::OutputMissing(output));
    }
    Ok(DecryptOutcome { output })
}

/// The cipher of a later audio track of an Adrm file: a track in the first
/// track's sample entry is under the same key, and a clear `mp4a` beside an
/// `aavd` first track is copied as it is.
///
/// # Arguments
///
/// * `primary` - The first audio track's sample entry.
/// * `kind` - This track's sample entry.
/// * `position` - This track's position among the audio tracks.
/// * `key` - The title's AES-128 key.
/// * `iv` - The title's CBC initialization vector.
///
/// # Errors
///
/// A track under another protection (CENC `enca`, or an unknown entry),
/// which the Adrm key cannot open and which must not be copied out as clear.
fn adrm_track_cipher(
    primary: SampleEntryKind,
    kind: SampleEntryKind,
    position: usize,
    key: [u8; 16],
    iv: [u8; 16],
) -> Result<SampleCipher> {
    if kind == primary {
        return Ok(SampleCipher::Adrm { key, iv });
    }
    match kind {
        SampleEntryKind::Mp4a => Ok(SampleCipher::Clear),
        SampleEntryKind::Aavd | SampleEntryKind::Enca | SampleEntryKind::Other(_) => {
            Err(DrmError::Native(format!(
                "audio track {position} is {kind:?} beside a {primary:?} first track; \
                 refusing to copy it without its own key"
            )))
        }
    }
}

/// Refuses a track whose samples use any sample description but the first.
///
/// A track's cipher is chosen from its first `stsd` entry, so a sample
/// naming another entry (which may be protected differently) would be
/// decrypted, or copied, under the wrong one.
///
/// # Errors
///
/// A sample of `track` that names another description.
fn one_description(track: &AudioTrack, position: usize) -> Result<()> {
    if track
        .samples
        .iter()
        .any(|sample| sample.description_index != 1)
    {
        return Err(DrmError::Native(format!(
            "audio track {position} uses more than its first sample description; \
             refusing rather than pick its cipher from one of them"
        )));
    }
    Ok(())
}

/// Native CENC decrypt for Audible Widevine media (and compatible CENC files).
///
/// Audible’s acquire path downloads a DASH **fragmented** CENC MP4 (`moof`/`senc`).
/// Progressive `enca` (constant_IV / `saiz`+`saio`) is supported as a general CENC
/// fallback when the input is not fragmented DASH.
///
/// The download is used up, as by [`decrypt_adrm_native`].
///
/// # Errors
///
/// A path that is refused, a key id or key that is not 16 bytes of hex, an
/// input that does not parse, a track whose `tenc` is missing or names
/// another key id, an `aavd` track, or an I/O failure while writing
/// `output`.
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
        one_description(track, position)?;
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
    remux_progressive_in_place(
        &input,
        &output,
        &RemuxOptions { trim, track: None },
        &mut decryptor,
    )?;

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
        assert!(!input.exists(), "scratch holds one copy of the title");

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

    /// A clear `mp4a` track beside an encrypted `aavd` one is copied as it
    /// is, not run through the Adrm cipher.
    #[test]
    fn a_clear_track_beside_an_aaxc_track_is_copied_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.aaxc");
        let output = dir.path().join("book.m4b");
        let secret = TestKey::random();
        let plain = plain_samples(4);
        let path = dir.path().join("clear.m4a");
        let clear: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; 48]).collect();
        // The fixture gives every track the first track's entry, so build the
        // aavd file and patch the second entry back to mp4a.
        encrypted_fixture(secret, &plain)
            .with_more_audio(clear.clone())
            .write(&path)
            .unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let second = bytes
            .windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"aavd")
            .nth(1)
            .map(|(at, _)| at)
            .unwrap();
        bytes[second..second + 4].copy_from_slice(b"mp4a");
        std::fs::write(&input, bytes).unwrap();

        decrypt_adrm_native(&input, &output, &secret.key_hex(), &secret.iv_hex(), None)
            .expect("decrypt");

        assert_eq!(payloads(&output), plain);
        let mp4 = parse_mp4(&output).unwrap();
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
        assert_eq!(read, clear);
    }

    #[test]
    fn a_later_track_under_other_protection_is_refused() {
        // The refusal does not depend on the key material.
        let key: [u8; 16] = rand::random();
        let iv: [u8; 16] = rand::random();
        assert!(matches!(
            adrm_track_cipher(SampleEntryKind::Aavd, SampleEntryKind::Enca, 1, key, iv),
            Err(DrmError::Native(_))
        ));
        assert!(matches!(
            adrm_track_cipher(SampleEntryKind::Mp4a, SampleEntryKind::Aavd, 1, key, iv),
            Err(DrmError::Native(_))
        ));
        assert!(matches!(
            adrm_track_cipher(SampleEntryKind::Aavd, SampleEntryKind::Aavd, 1, key, iv),
            Ok(SampleCipher::Adrm { .. })
        ));
    }

    /// A progressive CENC file: one `enca` track per entry of `tracks`, each
    /// sample CTR-encrypted under `key` from the constant IV `iv`, each
    /// track's `tenc` naming the key id in `kids` at its position.
    fn cenc_file(
        tracks: &[Vec<Vec<u8>>],
        kids: &[[u8; 16]],
        key: [u8; 16],
        iv: [u8; 16],
    ) -> Vec<u8> {
        use super::super::crypto::decrypt_cenc_sample_in_place;
        let encrypt = |samples: &[Vec<u8>]| -> Vec<Vec<u8>> {
            samples
                .iter()
                .map(|s| {
                    let mut s = s.clone();
                    decrypt_cenc_sample_in_place(&key, &iv, &mut s);
                    s
                })
                .collect()
        };
        let mut fixture = ProgressiveFixture {
            timescale: 1000,
            sample_duration: 100,
            ..ProgressiveFixture::default()
        }
        .with_sample_entry(b"enca")
        .with_samples(encrypt(&tracks[0]));
        for track in &tracks[1..] {
            fixture = fixture.with_more_audio(encrypt(track));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.mp4");
        fixture.write(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();

        let boxed = |kind: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut out = u32::try_from(8 + body.len())
                .unwrap()
                .to_be_bytes()
                .to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out
        };
        let sinf = |kid: &[u8; 16]| -> Vec<u8> {
            let frma = boxed(b"frma", b"mp4a");
            let schm = boxed(
                b"schm",
                &[&[0u8; 4][..], b"cenc", &0x0001_0000u32.to_be_bytes()].concat(),
            );
            // version 0: reserved, reserved, is_protected, per-sample IV size 0,
            // key id, then the constant IV.
            let tenc = boxed(
                b"tenc",
                &[&[0u8; 4][..], &[0, 0, 1, 0], kid, &[16], &iv].concat(),
            );
            let schi = boxed(b"schi", &tenc);
            boxed(b"sinf", &[frma, schm, schi].concat())
        };

        let ftyp_len =
            usize::try_from(u32::from_be_bytes(bytes[0..4].try_into().unwrap())).unwrap();
        let moov_len = usize::try_from(u32::from_be_bytes(
            bytes[ftyp_len..ftyp_len + 4].try_into().unwrap(),
        ))
        .unwrap();
        let mut moov = bytes[ftyp_len..ftyp_len + moov_len].to_vec();
        let entries: Vec<usize> = moov
            .windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"enca")
            .map(|(at, _)| at - 4)
            .collect();
        assert_eq!(entries.len(), tracks.len());
        // Last entry first, so earlier offsets stay right.
        for (index, &start) in entries.iter().enumerate().rev() {
            let size = usize::try_from(u32::from_be_bytes(
                moov[start..start + 4].try_into().unwrap(),
            ))
            .unwrap();
            let mut entry = moov[start..start + size].to_vec();
            entry.extend_from_slice(&sinf(&kids[index]));
            let grown = u32::try_from(entry.len()).unwrap();
            entry[0..4].copy_from_slice(&grown.to_be_bytes());
            moov = bookclerk_mp4::edit::splice_replace(&moov, start, start + size, &entry).unwrap();
        }
        let delta = i64::try_from(moov.len() - moov_len).unwrap();
        bookclerk_mp4::shift_chunk_offsets(&mut moov, 0, delta).unwrap();
        [&bytes[..ftyp_len], &moov[..], &bytes[ftyp_len + moov_len..]].concat()
    }

    /// Every protected track of a progressive CENC file is decrypted under
    /// its own `tenc`, and a track naming another key id fails the file.
    #[test]
    fn every_cenc_track_is_decrypted_and_a_foreign_key_id_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.mp4");
        let output = dir.path().join("book.m4b");
        let secret = TestKey::random();
        let kid = [0x42u8; 16];
        let first = plain_samples(5);
        let second: Vec<Vec<u8>> = (0..5u8).map(|i| vec![i; 33]).collect();
        std::fs::write(
            &input,
            cenc_file(
                &[first.clone(), second.clone()],
                &[kid, kid],
                secret.key,
                secret.iv,
            ),
        )
        .unwrap();

        decrypt_cenc_native(&input, &output, &hex::encode(kid), &secret.key_hex(), None)
            .expect("decrypt");
        assert_eq!(payloads(&output), first);
        let mp4 = parse_mp4(&output).unwrap();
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

        std::fs::write(
            &input,
            cenc_file(
                &[first, second],
                &[kid, [0x43u8; 16]],
                secret.key,
                secret.iv,
            ),
        )
        .unwrap();
        let err = decrypt_cenc_native(&input, &output, &hex::encode(kid), &secret.key_hex(), None)
            .expect_err("the second track is under another key id");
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

    #[test]
    fn a_track_using_a_second_sample_description_is_refused() {
        let sample = |description_index| bookclerk_mp4::SampleInfo {
            offset: 0,
            size: 1,
            start_cts: 0,
            duration: 1,
            chunk_index: 0,
            description_index,
        };
        let mut track = AudioTrack {
            trak: bookclerk_mp4::boxutil::BoxHeader {
                start: 0,
                size: 8,
                header_len: 8,
                kind: bookclerk_mp4::boxutil::FourCC(*b"trak"),
            },
            track_id: Some(1),
            enabled: true,
            chapter_track: None,
            timescale: 1,
            duration: 2,
            sample_entry_kind: SampleEntryKind::Mp4a,
            sample_entry_type_offset: 0,
            samples: vec![sample(1), sample(1)],
        };
        assert!(one_description(&track, 1).is_ok());
        track.samples[1] = sample(2);
        assert!(matches!(
            one_description(&track, 1),
            Err(DrmError::Native(_))
        ));
    }
}
