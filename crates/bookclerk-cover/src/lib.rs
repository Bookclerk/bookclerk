//! Cover image pipeline for untrusted cover art.
//!
//! A cover reaches the host as bytes a plugin downloaded from some public
//! website. Nothing about them is trusted: not the `Content-Type`, not the
//! extension, not the dimensions the header claims. [`process`] turns such
//! bytes into JPEGs the host can store and serve, in the [`CoverSizes`] it
//! asks for:
//!
//! 1. [`sniff`] reads the file signature and accepts only JPEG, PNG and WebP.
//! 2. The `image` crate decodes it with that format forced (never guessed)
//!    and with [`MAX_DIMENSION`] and [`MAX_DECODE_ALLOC`] as hard limits.
//! 3. Transparency is flattened onto white, so every output is plain RGB,
//!    and [`fingerprint`] hashes the picture for cover similarity.
//! 4. `fast_image_resize` (Lanczos3) fits the image into each
//!    [`CoverSize`], never enlarging it. A client asks for the smallest one
//!    that covers the pixels it draws on. An image that already fits a size
//!    is not encoded again for it: the full one is served instead.
//! 5. `jpeg-encoder` writes each size as a 4:4:4 JPEG (no chroma
//!    subsampling), at quality [`THUMB_QUALITY`] for the small sizes and
//!    [`FULL_QUALITY`] for the full one.
//!
//! A host makes the full image once, when it downloads a cover, and any other
//! size from that full image the first time somebody asks for it.
//!
//! Every codec here is pure Rust, and the function works on a byte slice with
//! no I/O, so the fuzzer and the tests drive exactly what the media worker
//! runs. [`wire`] is the frame format the host and the worker exchange,
//! [`token`] signs the cover URLs the daemon serves, and [`http_cache`]
//! holds the validators those answers carry.

pub mod fingerprint;
pub mod http_cache;
pub mod token;
pub mod wire;

use std::io::Cursor;

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, ImageFormat, ImageReader, Limits};

pub use fingerprint::{CoverFingerprint, Likeness};

/// Largest input accepted, in bytes. Matches the plugin ABI's
/// `maxImageBytes`, the most a media downloader may hand the host.
pub const MAX_INPUT_BYTES: usize = 10 * 1024 * 1024;

/// Widest or tallest image decoded, in pixels. Store covers are at most a
/// few thousand pixels on a side; anything larger is refused before decoding.
pub const MAX_DIMENSION: u32 = 5000;

/// Most memory the decoder may allocate for one image, in bytes.
pub const MAX_DECODE_ALLOC: u64 = 128 * 1024 * 1024;

/// Longest edge of the [`CoverSize::Full`] output, in pixels.
pub const FULL_MAX_EDGE: u32 = 2400;

/// JPEG quality of every output smaller than [`CoverSize::Full`].
pub const THUMB_QUALITY: u8 = 85;

/// JPEG quality of the [`CoverSize::Full`] output.
pub const FULL_QUALITY: u8 = 90;

/// An image format [`sniff`] recognizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverFormat {
    /// JPEG (`FF D8 FF`).
    Jpeg,
    /// PNG (the eight-byte PNG signature).
    Png,
    /// WebP (`RIFF` … `WEBP`).
    Webp,
}

impl CoverFormat {
    /// The `image` crate format to force when decoding.
    fn image_format(self) -> ImageFormat {
        match self {
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Png => ImageFormat::Png,
            Self::Webp => ImageFormat::WebP,
        }
    }
}

/// Reads the file signature of `bytes`.
///
/// # Arguments
///
/// * `bytes` - The start of the file (the whole file is fine).
///
/// # Returns
///
/// The format the signature names, or `None` for anything else, including
/// GIF, SVG, HTML and every text format.
#[must_use]
pub fn sniff(bytes: &[u8]) -> Option<CoverFormat> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(CoverFormat::Jpeg);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(CoverFormat::Png);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(CoverFormat::Webp);
    }
    None
}

/// One of the sizes [`process`] can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CoverSize {
    /// Fits in 128 × 128.
    Thumb,
    /// Fits in 240 × 240.
    Small,
    /// Fits in 360 × 360.
    Card,
    /// Fits in 540 × 540.
    Medium,
    /// Fits in 720 × 720.
    Large,
    /// Fits in 1080 × 1080.
    Huge,
    /// Fits in [`FULL_MAX_EDGE`] on its longer edge: the book page and the
    /// cover embedded into an acquired file.
    Full,
}

impl CoverSize {
    /// Every size, smallest first.
    pub const ALL: [Self; 7] = [
        Self::Thumb,
        Self::Small,
        Self::Card,
        Self::Medium,
        Self::Large,
        Self::Huge,
        Self::Full,
    ];

    /// The longest edge this size allows, in pixels.
    #[must_use]
    pub fn max_edge(self) -> u32 {
        match self {
            Self::Thumb => 128,
            Self::Small => 240,
            Self::Card => 360,
            Self::Medium => 540,
            Self::Large => 720,
            Self::Huge => 1080,
            Self::Full => FULL_MAX_EDGE,
        }
    }

    /// The size's name in URLs and file names (its [`Self::max_edge`] in
    /// pixels, such as `360`, or `full`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Thumb => "128",
            Self::Small => "240",
            Self::Card => "360",
            Self::Medium => "540",
            Self::Large => "720",
            Self::Huge => "1080",
            Self::Full => "full",
        }
    }

    /// Parses a name [`Self::as_str`] produces.
    ///
    /// # Arguments
    ///
    /// * `name` - One of the names, exactly.
    ///
    /// # Returns
    ///
    /// The size, or `None` for any other text.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.as_str() == name)
    }
}

impl CoverSize {
    /// The bit that stands for this size in [`CoverSizes::bits`].
    fn bit(self) -> u8 {
        match self {
            Self::Thumb => 1,
            Self::Small => 1 << 1,
            Self::Card => 1 << 2,
            Self::Medium => 1 << 3,
            Self::Large => 1 << 4,
            Self::Huge => 1 << 5,
            Self::Full => 1 << 6,
        }
    }
}

/// The sizes to make of one cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverSizes(u8);

impl CoverSizes {
    /// No image at all, for a caller that wants only the fingerprint.
    pub const NONE: Self = Self(0);

    /// Just `size`.
    #[must_use]
    pub fn only(size: CoverSize) -> Self {
        Self(size.bit())
    }

    /// Every size.
    #[must_use]
    pub fn all() -> Self {
        CoverSize::ALL.into_iter().fold(Self::NONE, Self::with)
    }

    /// These sizes and `size`.
    #[must_use]
    pub fn with(self, size: CoverSize) -> Self {
        Self(self.0 | size.bit())
    }

    /// Whether `size` is one of them.
    #[must_use]
    pub fn contains(self, size: CoverSize) -> bool {
        self.0 & size.bit() != 0
    }

    /// One bit for each size, the smallest size lowest.
    #[must_use]
    pub fn bits(self) -> u8 {
        self.0
    }

    /// Reads [`Self::bits`].
    ///
    /// # Returns
    ///
    /// `None` when a bit stands for no size.
    #[must_use]
    pub fn from_bits(bits: u8) -> Option<Self> {
        (bits & !Self::all().0 == 0).then_some(Self(bits))
    }
}

/// What [`process`] has for one [`CoverSize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rendition {
    /// The size was not asked for, and the full image is larger than it.
    NotMade,
    /// The image already fits the size, so the full one stands for it.
    AsFull,
    /// The JPEG made for the size.
    Jpeg(Vec<u8>),
}

/// The JPEGs [`process`] produced for one cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverSet {
    /// Width of the [`CoverSize::Full`] image, in pixels.
    pub width: u32,
    /// Height of the [`CoverSize::Full`] image, in pixels.
    pub height: u32,
    /// Perceptual hash of the decoded image, before any resizing.
    pub fingerprint: CoverFingerprint,
    /// Width of the decoded image before any resizing, in pixels; the
    /// size [`CoverSet::fingerprint`] was measured on.
    pub source_width: u32,
    /// Height of the decoded image before any resizing, in pixels.
    pub source_height: u32,
    /// What there is of each [`CoverSize`], in the order of
    /// [`CoverSize::ALL`]; never [`Rendition::AsFull`] for the full one.
    pub images: [Rendition; CoverSize::ALL.len()],
}

impl CoverSet {
    /// The JPEG to show for `size`: its own, or the full one that stands for
    /// it.
    ///
    /// # Returns
    ///
    /// `None` when that JPEG was not asked for.
    #[must_use]
    pub fn get(&self, size: CoverSize) -> Option<&[u8]> {
        match self.own(size) {
            Rendition::Jpeg(jpeg) => Some(jpeg),
            Rendition::NotMade => None,
            Rendition::AsFull => match self.own(CoverSize::Full) {
                Rendition::Jpeg(jpeg) => Some(jpeg),
                Rendition::NotMade | Rendition::AsFull => None,
            },
        }
    }

    /// What there is of `size` itself.
    #[must_use]
    pub fn own(&self, size: CoverSize) -> &Rendition {
        CoverSize::ALL
            .iter()
            .zip(&self.images)
            .find_map(|(&at, image)| (at == size).then_some(image))
            .unwrap_or(&Rendition::NotMade)
    }
}

/// Why [`process`] refused a cover.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoverError {
    /// The input was empty.
    #[error("empty image")]
    Empty,
    /// The input is larger than [`MAX_INPUT_BYTES`].
    #[error("image is larger than {MAX_INPUT_BYTES} bytes")]
    TooLarge,
    /// The signature is not JPEG, PNG or WebP.
    #[error("not a JPEG, PNG or WebP image")]
    UnknownFormat,
    /// The decoder refused the image or hit a limit.
    #[error("could not decode image: {0}")]
    Decode(String),
    /// Resizing failed.
    #[error("could not resize image: {0}")]
    Resize(String),
    /// Encoding failed.
    #[error("could not encode image: {0}")]
    Encode(String),
}

/// Sniffs, decodes, resizes and re-encodes one untrusted cover.
///
/// # Arguments
///
/// * `bytes` - The downloaded file, untrusted, or a full image an earlier
///   call made of it.
/// * `sizes` - The sizes to make. The full image is needed only once.
///
/// # Returns
///
/// The asked [`CoverSizes`] as JPEGs, and which of all sizes the image
/// already fits.
///
/// # Errors
///
/// A [`CoverError`] for an empty, oversized or unrecognized input, an image
/// over the decode limits, or a codec failure.
pub fn process(bytes: &[u8], sizes: CoverSizes) -> Result<CoverSet, CoverError> {
    if bytes.is_empty() {
        return Err(CoverError::Empty);
    }
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(CoverError::TooLarge);
    }
    let format = sniff(bytes).ok_or(CoverError::UnknownFormat)?;
    let source = decode(bytes, format)?;
    let (source_width, source_height) = (source.width, source.height);
    let fingerprint = fingerprint::fingerprint_rgb(source_width, source_height, &source.pixels);
    let full = if source.longest() > FULL_MAX_EDGE {
        resize(&source, fitted(source.width, source.height, FULL_MAX_EDGE))?
    } else {
        source
    };
    let mut images = [const { Rendition::NotMade }; CoverSize::ALL.len()];
    // Largest first, each made from the smallest image at least twice its
    // size: less work than starting from the full one every time, without
    // the blur of many small steps.
    let mut made: Vec<Rgb> = Vec::new();
    for (size, image) in CoverSize::ALL.into_iter().zip(&mut images).rev() {
        let edge = size.max_edge();
        if size == CoverSize::Full {
            if sizes.contains(size) {
                *image = Rendition::Jpeg(encode(&full, FULL_QUALITY, true)?);
            }
        } else if full.longest() <= edge {
            *image = Rendition::AsFull;
        } else if sizes.contains(size) {
            let from = made
                .iter()
                .rfind(|image| image.longest() >= edge * 2)
                .unwrap_or(&full);
            // The full image decides the shape, so a size has the same one
            // whichever others are made with it.
            let resized = resize(from, fitted(full.width, full.height, edge))?;
            *image = Rendition::Jpeg(encode(&resized, THUMB_QUALITY, false)?);
            made.push(resized);
        }
    }
    Ok(CoverSet {
        width: full.width,
        height: full.height,
        fingerprint,
        source_width,
        source_height,
        images,
    })
}

/// An RGB image with three bytes per pixel, row-major, no padding.
#[derive(Debug, Clone)]
struct Rgb {
    /// Width in pixels; at least one.
    width: u32,
    /// Height in pixels; at least one.
    height: u32,
    /// `width * height * 3` bytes.
    pixels: Vec<u8>,
}

impl Rgb {
    /// The longer side, in pixels.
    fn longest(&self) -> u32 {
        self.width.max(self.height)
    }
}

/// Decodes `bytes` as `format` under the limits, flattened to RGB on white.
fn decode(bytes: &[u8], format: CoverFormat) -> Result<Rgb, CoverError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format.image_format());
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|err| CoverError::Decode(err.to_string()))?;
    if image.width() == 0 || image.height() == 0 {
        return Err(CoverError::Decode("image has no pixels".into()));
    }
    Ok(flatten(image))
}

/// Converts any decoded image to RGB, blending transparency onto white.
fn flatten(image: DynamicImage) -> Rgb {
    let (width, height) = (image.width(), image.height());
    let pixels = if image.color().has_alpha() {
        let rgba = image.into_rgba8();
        let mut out = Vec::with_capacity(rgba.as_raw().len() / 4 * 3);
        for [r, g, b, a] in rgba.as_raw().as_chunks::<4>().0 {
            let alpha = u16::from(*a);
            for &channel in [r, g, b] {
                // channel * a + 255 * (255 - a), over 255, rounded.
                let blended = (u16::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255;
                out.push(u8::try_from(blended).unwrap_or(u8::MAX));
            }
        }
        out
    } else {
        image.into_rgb8().into_raw()
    };
    Rgb {
        width,
        height,
        pixels,
    }
}

/// The size `width × height` takes inside `edge × edge`, never enlarged.
///
/// # Returns
///
/// The new width and height, each at least one pixel.
#[must_use]
fn fitted(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= edge {
        return (width, height);
    }
    let scale = |side: u32| -> u32 {
        // side * edge / longest, rounded, in integer arithmetic.
        let scaled =
            (u64::from(side) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest);
        u32::try_from(scaled).unwrap_or(edge).clamp(1, edge)
    };
    (scale(width), scale(height))
}

/// Resizes `image` to `width` by `height` pixels, or clones it when it
/// already has that size.
fn resize(image: &Rgb, (width, height): (u32, u32)) -> Result<Rgb, CoverError> {
    if (width, height) == (image.width, image.height) {
        return Ok(image.clone());
    }
    let src = Image::from_vec_u8(
        image.width,
        image.height,
        image.pixels.clone(),
        PixelType::U8x3,
    )
    .map_err(|err| CoverError::Resize(err.to_string()))?;
    let mut dst = Image::new(width, height, PixelType::U8x3);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));
    Resizer::new()
        .resize(&src, &mut dst, &options)
        .map_err(|err| CoverError::Resize(err.to_string()))?;
    Ok(Rgb {
        width,
        height,
        pixels: dst.into_vec(),
    })
}

/// Encodes `image` as a 4:4:4 JPEG with optimized Huffman tables.
fn encode(image: &Rgb, quality: u8, progressive: bool) -> Result<Vec<u8>, CoverError> {
    let width = u16::try_from(image.width).map_err(|_| CoverError::Encode("too wide".into()))?;
    let height = u16::try_from(image.height).map_err(|_| CoverError::Encode("too tall".into()))?;
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    encoder.set_optimized_huffman_tables(true);
    encoder.set_progressive(progressive);
    encoder
        .encode(&image.pixels, width, height, jpeg_encoder::ColorType::Rgb)
        .map_err(|err| CoverError::Encode(err.to_string()))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The low byte of a coordinate.
    fn byte(v: u32) -> u8 {
        v.to_le_bytes()[0]
    }

    /// A `width × height` PNG of a diagonal gradient, with alpha when asked.
    fn png(width: u32, height: u32, alpha: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let image = if alpha {
            DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| {
                image::Rgba([byte(x), byte(y), 128, 0])
            }))
        } else {
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([byte(x), byte(y), 128])
            }))
        };
        image
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .expect("encode png");
        out
    }

    /// Decodes a JPEG output to its dimensions and first pixel.
    fn jpeg_info(bytes: &[u8]) -> (u32, u32, [u8; 3]) {
        assert_eq!(sniff(bytes), Some(CoverFormat::Jpeg));
        let image = image::load_from_memory_with_format(bytes, ImageFormat::Jpeg)
            .expect("decode output")
            .into_rgb8();
        let first = image.get_pixel(0, 0).0;
        (image.width(), image.height(), first)
    }

    #[test]
    fn sniff_reads_signatures_only() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(CoverFormat::Jpeg));
        assert_eq!(sniff(&png(1, 1, false)), Some(CoverFormat::Png));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(CoverFormat::Webp));
        for other in [
            &b""[..],
            b"\xFF\xD8",
            b"GIF89a",
            b"<svg xmlns=",
            b"<!doctype html>",
            b"RIFF\0\0\0\0WAVE",
            b"RIFF\0\0\0\0WEB",
        ] {
            assert_eq!(sniff(other), None, "{other:?}");
        }
    }

    #[test]
    fn sizes_round_trip_their_names() {
        for size in CoverSize::ALL {
            assert_eq!(CoverSize::parse(size.as_str()), Some(size));
        }
        for bad in ["", "64", "FULL", "full ", "1280"] {
            assert_eq!(CoverSize::parse(bad), None, "{bad:?}");
        }
        assert!(CoverSize::ALL.is_sorted_by(|a, b| a.max_edge() < b.max_edge()));
    }

    #[test]
    fn fitted_keeps_aspect_and_never_enlarges() {
        assert_eq!(fitted(100, 50, 128), (100, 50));
        assert_eq!(fitted(1000, 1000, 128), (128, 128));
        assert_eq!(fitted(2000, 1000, 360), (360, 180));
        assert_eq!(fitted(1000, 3000, 360), (120, 360));
        assert_eq!(fitted(5000, 1, 128), (128, 1));
    }

    #[test]
    fn process_writes_every_size_as_jpeg() {
        let set = process(&png(3000, 1500, false), CoverSizes::all()).expect("processed");
        assert_eq!((set.width, set.height), (2400, 1200));
        assert_eq!((set.source_width, set.source_height), (3000, 1500));
        assert_eq!(jpeg_info(set.get(CoverSize::Full).expect("made")).0, 2400);
        let (w, h, _) = jpeg_info(set.get(CoverSize::Card).expect("made"));
        assert_eq!((w, h), (360, 180));
        let (w, h, _) = jpeg_info(set.get(CoverSize::Thumb).expect("made"));
        assert_eq!((w, h), (128, 64));
        for size in CoverSize::ALL {
            let (w, h, _) = jpeg_info(set.get(size).expect("made"));
            assert_eq!((w, h), (size.max_edge(), size.max_edge() / 2), "{size:?}");
        }
    }

    /// Sizes the image already fits hold nothing of their own; the full
    /// image is served for them.
    #[test]
    fn sizes_an_image_fits_are_served_the_full_one() {
        let set = process(&png(500, 500, false), CoverSizes::all()).expect("processed");
        for size in CoverSize::ALL {
            let smaller = size.max_edge() < 500;
            assert_eq!(
                set.own(size) == &Rendition::AsFull,
                !smaller && size != CoverSize::Full,
                "{size:?}"
            );
            let shown = if smaller { size.max_edge() } else { 500 };
            assert_eq!(jpeg_info(set.get(size).expect("made")).0, shown, "{size:?}");
        }
    }

    #[test]
    fn only_the_sizes_asked_for_are_made() {
        let source = png(500, 500, false);
        let first = process(
            &source,
            CoverSizes::only(CoverSize::Full).with(CoverSize::Card),
        )
        .expect("processed");
        assert_eq!(first.own(CoverSize::Thumb), &Rendition::NotMade);
        assert_eq!(first.get(CoverSize::Thumb), None);
        assert_eq!(first.own(CoverSize::Large), &Rendition::AsFull);
        assert_eq!(jpeg_info(first.get(CoverSize::Card).expect("made")).0, 360);
        // Another size, made later from the full image.
        let full = first.get(CoverSize::Full).expect("made");
        let later = process(full, CoverSizes::only(CoverSize::Thumb)).expect("processed");
        assert_eq!(jpeg_info(later.get(CoverSize::Thumb).expect("made")).0, 128);
        assert_eq!(later.get(CoverSize::Large), None, "no full image was made");
        // None at all still has the fingerprint.
        let none = process(&source, CoverSizes::NONE).expect("processed");
        assert_eq!(none.fingerprint, first.fingerprint);
        assert!(CoverSize::ALL.iter().all(|&size| none.get(size).is_none()));
    }

    /// Rounding 361 × 182 to 360 px and that to 128 px would lose a row.
    #[test]
    fn a_size_has_one_shape_whichever_others_are_made() {
        let source = png(361, 182, false);
        for sizes in [CoverSizes::all(), CoverSizes::only(CoverSize::Thumb)] {
            let set = process(&source, sizes).expect("processed");
            let (w, h, _) = jpeg_info(set.get(CoverSize::Thumb).expect("made"));
            assert_eq!((w, h), (128, 65), "{sizes:?}");
        }
    }

    #[test]
    fn sizes_round_trip_as_bits() {
        for bits in 0..=u8::MAX {
            let sizes = CoverSizes::from_bits(bits);
            assert_eq!(sizes.map(CoverSizes::bits), (bits < 128).then_some(bits));
        }
        for size in CoverSize::ALL {
            let only = CoverSizes::only(size);
            assert!(CoverSize::ALL
                .into_iter()
                .all(|other| only.contains(other) == (other == size)));
        }
    }

    #[test]
    fn process_keeps_small_images_at_their_size() {
        let set = process(&png(100, 80, false), CoverSizes::all()).expect("processed");
        assert_eq!((set.width, set.height), (100, 80));
        let (w, h, _) = jpeg_info(set.get(CoverSize::Thumb).expect("made"));
        assert_eq!((w, h), (100, 80));
    }

    #[test]
    fn transparency_becomes_white() {
        let set = process(&png(16, 16, true), CoverSizes::all()).expect("processed");
        let (_, _, first) = jpeg_info(set.get(CoverSize::Thumb).expect("made"));
        assert!(first.iter().all(|&c| c > 245), "{first:?}");
    }

    #[test]
    fn process_refuses_what_is_not_a_cover() {
        assert_eq!(process(&[], CoverSizes::all()), Err(CoverError::Empty));
        assert_eq!(
            process(&vec![0xFF; MAX_INPUT_BYTES + 1], CoverSizes::NONE),
            Err(CoverError::TooLarge)
        );
        assert_eq!(
            process(b"GIF89a.....", CoverSizes::all()),
            Err(CoverError::UnknownFormat)
        );
        assert_eq!(
            process(b"<html>not an image</html>", CoverSizes::all()),
            Err(CoverError::UnknownFormat)
        );
        assert!(matches!(
            process(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0], CoverSizes::all()),
            Err(CoverError::Decode(_))
        ));
        let mut truncated = png(64, 64, false);
        truncated.truncate(40);
        assert!(matches!(
            process(&truncated, CoverSizes::NONE),
            Err(CoverError::Decode(_))
        ));
    }

    #[test]
    fn process_refuses_oversized_dimensions() {
        let wide = png(MAX_DIMENSION + 1, 1, false);
        assert!(matches!(
            process(&wide, CoverSizes::NONE),
            Err(CoverError::Decode(_))
        ));
    }
}
