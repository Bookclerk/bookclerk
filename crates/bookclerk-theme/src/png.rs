//! The check a theme's logo passes: a small, well-formed, still PNG.

/// Largest logo file, in bytes.
pub const MAX_LOGO_BYTES: usize = 32 * 1024;
/// Smallest logo height, in pixels: it is drawn about 30 high.
pub const MIN_LOGO_HEIGHT: u32 = 30;
/// Largest logo width or height, in pixels.
pub const MAX_LOGO_SIDE: u32 = 1024;
/// Most times wider than high a logo may be, so it fits a phone's top bar.
pub const MAX_LOGO_ASPECT: u32 = 6;

/// The eight bytes every PNG starts with.
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Why a logo was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LogoProblem {
    /// Longer than [`MAX_LOGO_BYTES`].
    #[error("is larger than {MAX_LOGO_BYTES} bytes")]
    TooLarge,
    /// Not a PNG, or its chunks are damaged, out of place or not allowed.
    #[error("is not a well-formed PNG")]
    Malformed,
    /// An animated PNG.
    #[error("is animated")]
    Animated,
    /// Too small, too large or too wide.
    #[error(
        "must be {MIN_LOGO_HEIGHT} to {MAX_LOGO_SIDE} pixels high, at most {MAX_LOGO_SIDE} wide and at most {MAX_LOGO_ASPECT} times as wide as high"
    )]
    Dimensions,
}

/// A logo that passed the check, with its size read from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logo {
    /// The PNG, as it was in the package.
    bytes: Vec<u8>,
    /// Width in pixels.
    width: u32,
    /// Height in pixels.
    height: u32,
}

impl Logo {
    /// Checks a PNG and keeps it.
    ///
    /// Walks every chunk: header first, each checksum right, only the
    /// format's own critical chunks, image data present, nothing after the
    /// end. The pixels are not decoded.
    ///
    /// # Errors
    ///
    /// A [`LogoProblem`] naming the broken rule.
    pub fn new(bytes: Vec<u8>) -> Result<Self, LogoProblem> {
        if bytes.len() > MAX_LOGO_BYTES {
            return Err(LogoProblem::TooLarge);
        }
        let (width, height) = dimensions(&bytes)?;
        let fits = (MIN_LOGO_HEIGHT..=MAX_LOGO_SIDE).contains(&height)
            && (1..=MAX_LOGO_SIDE).contains(&width)
            && width <= height * MAX_LOGO_ASPECT;
        if fits {
            Ok(Self {
                bytes,
                width,
                height,
            })
        } else {
            Err(LogoProblem::Dimensions)
        }
    }

    /// The PNG file.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }
}

/// Walks the chunks and returns the header's width and height.
fn dimensions(bytes: &[u8]) -> Result<(u32, u32), LogoProblem> {
    let mut rest = bytes
        .strip_prefix(&SIGNATURE)
        .ok_or(LogoProblem::Malformed)?;
    let mut size = None;
    let mut has_data = false;
    loop {
        let (kind, data, after) = chunk(rest).ok_or(LogoProblem::Malformed)?;
        rest = after;
        match (kind, size) {
            (b"IHDR", None) => size = Some(header(data).ok_or(LogoProblem::Malformed)?),
            // Anything before the header, or a second header.
            (_, None) | (b"IHDR", Some(_)) => return Err(LogoProblem::Malformed),
            (b"IEND", Some(size)) => {
                return if data.is_empty() && has_data && rest.is_empty() {
                    Ok(size)
                } else {
                    Err(LogoProblem::Malformed)
                };
            }
            (b"IDAT", Some(_)) => has_data = true,
            (b"PLTE", Some(_)) => {}
            (b"acTL" | b"fcTL" | b"fdAT", Some(_)) => return Err(LogoProblem::Animated),
            // Lower case first letter: a chunk a reader may skip.
            (kind, Some(_)) if kind[0].is_ascii_lowercase() => {}
            (_, Some(_)) => return Err(LogoProblem::Malformed),
        }
    }
}

/// Splits one chunk off: its type, its data and what follows it, when it is
/// whole and its checksum is right.
fn chunk(bytes: &[u8]) -> Option<(&[u8; 4], &[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<4>()?;
    let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
    let checked = rest.get(..length.checked_add(4)?)?;
    let (kind, data) = checked.split_first_chunk::<4>()?;
    let (sum, after) = rest[checked.len()..].split_first_chunk::<4>()?;
    (crc32(checked) == u32::from_be_bytes(*sum)).then_some((kind, data, after))
}

/// Width and height of an `IHDR` whose other fields are values the format
/// defines.
fn header(data: &[u8]) -> Option<(u32, u32)> {
    let data: &[u8; 13] = data.try_into().ok()?;
    let [w0, w1, w2, w3, h0, h1, h2, h3, depth, color, compression, filter, interlace] = *data;
    let depth_fits = match color {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(depth, 8 | 16),
        _ => false,
    };
    (depth_fits && compression == 0 && filter == 0 && interlace <= 1).then(|| {
        (
            u32::from_be_bytes([w0, w1, w2, w3]),
            u32::from_be_bytes([h0, h1, h2, h3]),
        )
    })
}

/// The PNG checksum (CRC-32, reflected polynomial `edb88320`).
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One chunk with its length and checksum.
    fn part(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        let mut out = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
        out
    }

    /// A PNG of the given size whose image data is not decodable.
    pub fn png(width: u32, height: u32, extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut head = width.to_be_bytes().to_vec();
        head.extend_from_slice(&height.to_be_bytes());
        head.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut out = SIGNATURE.to_vec();
        out.extend(part(b"IHDR", &head));
        for (kind, data) in extra {
            out.extend(part(kind, data));
        }
        out.extend(part(b"IDAT", b"x"));
        out.extend(part(b"IEND", b""));
        out
    }

    #[test]
    fn a_small_still_png_passes() {
        let logo = Logo::new(png(120, 40, &[(b"tEXt", b"a")])).unwrap();
        assert_eq!((logo.width(), logo.height()), (120, 40));
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn damaged_animated_and_oversized_files_do_not() {
        let good = png(40, 40, &[]);
        for cut in 0..good.len() {
            assert_eq!(
                Logo::new(good[..cut].to_vec()),
                Err(LogoProblem::Malformed),
                "{cut}"
            );
        }
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(Logo::new(trailing), Err(LogoProblem::Malformed));
        let mut flipped = good;
        flipped[20] ^= 1;
        assert_eq!(Logo::new(flipped), Err(LogoProblem::Malformed));
        assert_eq!(
            Logo::new(png(40, 40, &[(b"acTL", b"")])),
            Err(LogoProblem::Animated)
        );
        assert_eq!(
            Logo::new(png(40, 40, &[(b"XXXX", b"")])),
            Err(LogoProblem::Malformed)
        );
        for (w, h) in [
            (0, 40),
            (40, 0),
            (40, 29),
            (1025, 1024),
            (400, 40),
            (40, 1025),
        ] {
            assert_eq!(
                Logo::new(png(w, h, &[])),
                Err(LogoProblem::Dimensions),
                "{w}x{h}"
            );
        }
        assert_eq!(
            Logo::new(vec![0; MAX_LOGO_BYTES + 1]),
            Err(LogoProblem::TooLarge)
        );
    }
}
