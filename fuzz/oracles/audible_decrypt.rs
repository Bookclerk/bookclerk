//! Shared oracle for the `audible_decrypt` fuzz target and the Audible
//! plugin's corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a downloaded title. The plugin decrypts it in its progressive
//! passes, CENC (`enca`, one `tenc` per track) and Adrm (`aavd`), keeping
//! every audio track. With a fixed key the oracle runs the CENC pass under
//! two key ids and the Adrm pass once, and checks:
//!
//! - nothing panics;
//! - a file with a protected (`enca`) track never opens under both key ids,
//!   since every such track must name the key id it is under;
//! - a file with an `enca` track never passes as Adrm;
//! - a pass that succeeds on a progressive input keeps every input audio
//!   track that has samples, in order, with the same sample sizes, and no
//!   output track still claims protection;
//! - a CENC pass over an input whose tracks are all clear `mp4a` copies the
//!   payloads unchanged.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use bookclerk_mp4::{parse_mp4, AudioTrack, Mp4File, SampleEntryKind};
use bookclerk_plugin_source_audible::{decrypt_adrm_native, decrypt_cenc_native};

/// Largest input worth decrypting; real headers fit well inside this.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// The content key every pass is given.
pub const KEY: &str = "000102030405060708090a0b0c0d0e0f";
/// The key id the seeds' `tenc` boxes name.
pub const KID: &str = "00112233445566778899aabbccddeeff";
/// A second key id, which no seed names.
const OTHER_KID: &str = "ffeeddccbbaa99887766554433221100";
/// The Adrm initialization vector.
pub const IV: &str = "f0e0d0c0b0a090807060504030201000";

/// Every audio track of `mp4`, the first first.
fn tracks(mp4: &Mp4File) -> Vec<&AudioTrack> {
    std::iter::once(&mp4.audio).chain(&mp4.more_audio).collect()
}

/// Every sample payload of `track` in `path`.
fn payloads(path: &Path, track: &AudioTrack) -> Vec<Vec<u8>> {
    let mut file = File::open(path).expect("open");
    track
        .samples
        .iter()
        .map(|sample| {
            let mut buf = vec![0u8; usize::try_from(sample.size).expect("size")];
            file.seek(SeekFrom::Start(sample.offset)).expect("seek");
            file.read_exact(&mut buf)
                .expect("a written sample lies inside the file");
            buf
        })
        .collect()
}

/// Checks a pass's output against its progressive input.
fn check_output(source: &Mp4File, output: &Path) {
    let written = parse_mp4(output).expect("a decrypted file parses");
    let want: Vec<&AudioTrack> = tracks(source)
        .into_iter()
        .filter(|track| !track.samples.is_empty())
        .collect();
    let have = tracks(&written);
    assert_eq!(
        have.len(),
        want.len(),
        "every audio track with samples is kept"
    );
    for (want, have) in want.iter().zip(&have) {
        let sizes = |t: &AudioTrack| t.samples.iter().map(|s| s.size).collect::<Vec<_>>();
        assert_eq!(sizes(have), sizes(want), "sample sizes are kept");
        assert!(
            !matches!(
                have.sample_entry_kind,
                SampleEntryKind::Aavd | SampleEntryKind::Enca
            ),
            "a decrypted track no longer claims protection"
        );
    }
}

/// Whether the top-level boxes of `bytes` make it a fragmented (DASH) file
/// the plugin decrypts by its fragment path: a top-level `moof`, or a
/// `dash` brand beside a top-level `sidx`. Bytes inside `mdat` or `free`
/// never count.
pub fn looks_fragmented(bytes: &[u8]) -> bool {
    let (mut dash_brand, mut sidx, mut moof) = (false, false, false);
    let mut pos = 0usize;
    while let Some(header) = bytes.get(pos..pos.saturating_add(8)) {
        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let kind = &header[4..8];
        let size = match size32 {
            0 => bytes.len() - pos,
            1 => match bytes.get(pos + 8..pos + 16) {
                Some(large) => {
                    let mut wide = [0u8; 8];
                    wide.copy_from_slice(large);
                    usize::try_from(u64::from_be_bytes(wide)).unwrap_or(usize::MAX)
                }
                None => break,
            },
            n => usize::try_from(n).unwrap_or(usize::MAX),
        };
        if size < 8 {
            break;
        }
        match kind {
            b"ftyp" => {
                // The body follows the 16-byte header of a 64-bit size.
                let header_len = if size32 == 1 { 16 } else { 8 };
                let body = bytes.get(pos + header_len..pos.saturating_add(size).min(bytes.len()));
                dash_brand = body.is_some_and(|body| {
                    body.chunks(4)
                        .enumerate()
                        .any(|(index, brand)| index != 1 && brand == b"dash")
                });
            }
            b"sidx" => sidx = true,
            b"moof" => moof = true,
            _ => {}
        }
        if size32 == 0 {
            break;
        }
        pos = pos.saturating_add(size);
    }
    moof || (dash_brand && sidx)
}

/// Runs the invariants on the input at `input`, writing to `output`.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(input: &Path, output: &Path, bytes: &[u8]) {
    // A fragmented (DASH) input takes another path, with one track out.
    let fragmented = looks_fragmented(bytes);
    let source = parse_mp4(input).ok().filter(|_| !fragmented);
    let protected = source.as_ref().is_some_and(|mp4| {
        tracks(mp4)
            .iter()
            .any(|t| t.sample_entry_kind == SampleEntryKind::Enca)
    });
    let all_clear = source.as_ref().is_some_and(|mp4| {
        tracks(mp4)
            .iter()
            .all(|t| t.sample_entry_kind == SampleEntryKind::Mp4a)
    });

    // A decrypt uses its input up, so each works on a copy.
    let download = output.with_extension("download");
    let mut opened = 0;
    for kid in [KID, OTHER_KID] {
        let _ = std::fs::remove_file(output);
        std::fs::write(&download, bytes).expect("write the download");
        if decrypt_cenc_native(&download, output, kid, KEY, None).is_err() {
            continue;
        }
        assert!(!download.exists(), "one copy of the title is left");
        opened += 1;
        if let Some(source) = &source {
            check_output(source, output);
            if all_clear {
                let written = parse_mp4(output).expect("a decrypted file parses");
                for (want, have) in tracks(source)
                    .iter()
                    .filter(|t| !t.samples.is_empty())
                    .zip(tracks(&written))
                {
                    assert_eq!(
                        payloads(output, have),
                        payloads(input, want),
                        "a clear track is copied unchanged"
                    );
                }
            }
        }
    }
    if protected {
        assert!(opened < 2, "a protected track opened under two key ids");
    }

    let _ = std::fs::remove_file(output);
    std::fs::write(&download, bytes).expect("write the download");
    if decrypt_adrm_native(&download, output, KEY, IV, None).is_ok() {
        assert!(!download.exists(), "one copy of the title is left");
        assert!(!protected, "a CENC track passed as Adrm");
        if let Some(source) = &source {
            check_output(source, output);
        }
    }
    let _ = std::fs::remove_file(&download);
}
