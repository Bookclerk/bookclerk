//! Shared oracle for the `cover_process` fuzz target and the
//! `bookclerk-cover` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A cover is downloaded from any public website, so its bytes are
//! untrusted. The invariants, checked against independent readings of the
//! input signature and the output JPEG headers rather than the `image`
//! crate the pipeline decodes with:
//!
//! - an input without a JPEG, PNG or WebP signature is refused;
//! - every accepted cover yields baseline-or-progressive JPEGs that
//!   start with SOI, end with EOI and have three components sampled 1×1
//!   (4:4:4, never 4:2:0);
//! - the full image's frame header matches the reported size and fits in
//!   2400 px; the full one stands for each smaller size it already fits, and
//!   any other has an image whose longer side is that size and whose shorter
//!   side keeps the shape to within a pixel;
//! - one size asked for alone, from the full image as the cache does it, is
//!   the only image made and has the same dimensions.

use bookclerk_cover::{process, CoverError, CoverSet, CoverSize, CoverSizes, Rendition};

/// The longer side of each size below the full one, in pixels.
const EDGES: [u32; 6] = [128, 240, 360, 540, 720, 1080];

/// Longest side of a full image, in pixels.
const FULL_EDGE: u32 = 2400;

/// Largest input worth checking; decoding is the expensive part.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The would-be cover file.
///
/// # Panics
///
/// When the pipeline disagrees with the oracle.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let result = process(data, CoverSizes::all());
    if data.is_empty() {
        assert_eq!(result, Err(CoverError::Empty));
        return;
    }
    if !has_signature(data) {
        assert_eq!(
            result,
            Err(CoverError::UnknownFormat),
            "accepted {} bytes without a signature",
            data.len()
        );
        return;
    }
    let Ok(set) = result else {
        return;
    };
    let [smaller @ .., full] = &set.images;
    let full = jpeg(full).expect("a full image");
    let (width, height) = frame(full).expect("full image is a JPEG");
    assert_eq!((width, height), (set.width, set.height), "reported size");
    assert!(width >= 1 && height >= 1, "empty image");
    let longest = width.max(height);
    assert!(longest <= FULL_EDGE, "{width}x{height} is over the limit");
    assert_eq!(smaller.len(), EDGES.len(), "one image for each size");
    for (image, edge) in smaller.iter().zip(EDGES) {
        if longest <= edge {
            assert_eq!(image, &Rendition::AsFull, "{edge} repeats the full image");
            continue;
        }
        let (w, h) = frame(jpeg(image).expect("an image")).expect("smaller image is a JPEG");
        assert_eq!(w.max(h), edge, "{w}x{h} for {edge}");
        for (side, of) in [(w, width), (h, height)] {
            // side / edge = of / longest, to within a pixel and never zero.
            let exact = u64::from(of) * u64::from(edge);
            let off = (u64::from(side) * u64::from(longest)).abs_diff(exact);
            assert!(
                side >= 1 && (off <= u64::from(longest) || side == 1),
                "{w}x{h} is not the shape of {width}x{height}"
            );
        }
    }
    check_alone(&set, full);
}

/// Checks that the thumbnail asked for alone, from the full image, is all
/// that is made and is as large as the one made with the others.
fn check_alone(set: &CoverSet, full: &[u8]) {
    let alone = process(full, CoverSizes::only(CoverSize::Thumb)).expect("full image reads back");
    let [thumb, others @ ..] = &alone.images;
    assert!(
        others.iter().all(|image| jpeg(image).is_none()),
        "made a size nobody asked for"
    );
    assert_eq!(
        jpeg(thumb).map(frame),
        jpeg(&set.images[0]).map(frame),
        "another size from the full image"
    );
}

/// The JPEG of a size, when one was made.
fn jpeg(image: &Rendition) -> Option<&[u8]> {
    match image {
        Rendition::Jpeg(jpeg) => Some(jpeg),
        Rendition::NotMade | Rendition::AsFull => None,
    }
}

/// Whether `data` starts with a JPEG, PNG or WebP signature, read byte by
/// byte.
fn has_signature(data: &[u8]) -> bool {
    let jpeg = data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF;
    let png = data.len() >= 8 && data[..8] == [137, 80, 78, 71, 13, 10, 26, 10];
    let webp = data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP";
    jpeg || png || webp
}

/// Width and height from a JPEG's frame header, after checking the SOI and
/// EOI markers and 4:4:4 sampling.
///
/// # Returns
///
/// `None` when the bytes are not such a JPEG.
fn frame(jpeg: &[u8]) -> Option<(u32, u32)> {
    if jpeg.len() < 4 || jpeg[..2] != [0xFF, 0xD8] || jpeg[jpeg.len() - 2..] != [0xFF, 0xD9] {
        return None;
    }
    let mut at = 2;
    loop {
        if *jpeg.get(at)? != 0xFF {
            return None;
        }
        let marker = *jpeg.get(at + 1)?;
        let len = usize::from(*jpeg.get(at + 2)?) << 8 | usize::from(*jpeg.get(at + 3)?);
        let segment = jpeg.get(at + 4..at + 2 + len)?;
        // SOF0 (baseline) or SOF2 (progressive), Huffman-coded.
        if marker == 0xC0 || marker == 0xC2 {
            let height = u32::from(segment[1]) << 8 | u32::from(segment[2]);
            let width = u32::from(segment[3]) << 8 | u32::from(segment[4]);
            let components = usize::from(segment[5]);
            if components != 3 || segment.len() < 6 + 3 * components {
                return None;
            }
            for component in 0..components {
                if segment[6 + 3 * component + 1] != 0x11 {
                    return None;
                }
            }
            return Some((width, height));
        }
        if marker == 0xDA {
            return None;
        }
        at += 2 + len;
    }
}
