//! A cover's perceptual fingerprint: 64 bits that stay nearly the same when
//! the picture is rescaled, recompressed or slightly recoloured, so two
//! copies of one cover can be told apart from two different covers by
//! counting the bits that differ.
//!
//! The method is the usual DCT hash (pHash): the image is reduced to a
//! 32 × 32 greyscale grid, a 2-D discrete cosine transform keeps its 8 × 8
//! lowest frequencies, and each of those 64 coefficients becomes one bit,
//! set when it is above their median. Everything is integer arithmetic over
//! a fixed coefficient table, so every platform computes the same bits.

/// Side of the greyscale grid the image is reduced to.
const GRID: usize = 32;

/// Side of the block of lowest frequencies kept.
const KEPT: usize = 8;

/// `round(2^14 · cos((2x + 1)uπ / 64))` for frequency `u` (row) and grid
/// position `x` (column): the DCT-II basis, in fixed point.
const BASIS: [[i64; GRID]; KEPT] = [
    [
        16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384,
        16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384, 16384,
        16384, 16384, 16384, 16384, 16384, 16384,
    ],
    [
        16364, 16207, 15893, 15426, 14811, 14053, 13160, 12140, 11003, 9760, 8423, 7005, 5520,
        3981, 2404, 804, -804, -2404, -3981, -5520, -7005, -8423, -9760, -11003, -12140, -13160,
        -14053, -14811, -15426, -15893, -16207, -16364,
    ],
    [
        16305, 15679, 14449, 12665, 10394, 7723, 4756, 1606, -1606, -4756, -7723, -10394, -12665,
        -14449, -15679, -16305, -16305, -15679, -14449, -12665, -10394, -7723, -4756, -1606, 1606,
        4756, 7723, 10394, 12665, 14449, 15679, 16305,
    ],
    [
        16207, 14811, 12140, 8423, 3981, -804, -5520, -9760, -13160, -15426, -16364, -15893,
        -14053, -11003, -7005, -2404, 2404, 7005, 11003, 14053, 15893, 16364, 15426, 13160, 9760,
        5520, 804, -3981, -8423, -12140, -14811, -16207,
    ],
    [
        16069, 13623, 9102, 3196, -3196, -9102, -13623, -16069, -16069, -13623, -9102, -3196, 3196,
        9102, 13623, 16069, 16069, 13623, 9102, 3196, -3196, -9102, -13623, -16069, -16069, -13623,
        -9102, -3196, 3196, 9102, 13623, 16069,
    ],
    [
        15893, 12140, 5520, -2404, -9760, -14811, -16364, -14053, -8423, -804, 7005, 13160, 16207,
        15426, 11003, 3981, -3981, -11003, -15426, -16207, -13160, -7005, 804, 8423, 14053, 16364,
        14811, 9760, 2404, -5520, -12140, -15893,
    ],
    [
        15679, 10394, 1606, -7723, -14449, -16305, -12665, -4756, 4756, 12665, 16305, 14449, 7723,
        -1606, -10394, -15679, -15679, -10394, -1606, 7723, 14449, 16305, 12665, 4756, -4756,
        -12665, -16305, -14449, -7723, 1606, 10394, 15679,
    ],
    [
        15426, 8423, -2404, -12140, -16364, -13160, -3981, 7005, 14811, 15893, 9760, -804, -11003,
        -16207, -14053, -5520, 5520, 14053, 16207, 11003, 804, -9760, -15893, -14811, -7005, 3981,
        13160, 16364, 12140, 2404, -8423, -15426,
    ],
];

/// A cover's 64-bit perceptual hash.
///
/// Bit `8u + v` (from the least significant) is frequency `(u, v)` of the
/// 8 × 8 block, set when the coefficient is above the block's median.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CoverFingerprint(u64);

impl CoverFingerprint {
    /// Most bits two fingerprints may differ by to be read as the same
    /// picture (a starting threshold, to be tuned on real libraries).
    pub const SAME_MAX_DISTANCE: u32 = 8;

    /// Fewest bits two fingerprints must differ by to be read as different
    /// pictures; between the two thresholds the answer is unsure.
    pub const DIFFERENT_MIN_DISTANCE: u32 = 21;

    /// The fingerprint whose bits are `bits`.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// The 64 bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// The bits as a signed integer, the form a database column holds:
    /// the same 64 bits, reinterpreted.
    #[must_use]
    pub const fn to_stored(self) -> i64 {
        i64::from_ne_bytes(self.0.to_ne_bytes())
    }

    /// The fingerprint a database column holds ([`Self::to_stored`]).
    #[must_use]
    pub const fn from_stored(stored: i64) -> Self {
        Self(u64::from_ne_bytes(stored.to_ne_bytes()))
    }

    /// The four 16-bit bands, lowest bits first. Two fingerprints at most
    /// three bits apart share at least one band exactly, so an equality
    /// lookup on each band finds every near-duplicate.
    #[must_use]
    pub const fn bands(self) -> [u16; 4] {
        let bytes = self.0.to_le_bytes();
        [
            u16::from_le_bytes([bytes[0], bytes[1]]),
            u16::from_le_bytes([bytes[2], bytes[3]]),
            u16::from_le_bytes([bytes[4], bytes[5]]),
            u16::from_le_bytes([bytes[6], bytes[7]]),
        ]
    }

    /// How many bits differ (the Hamming distance), 0 to 64.
    #[must_use]
    pub const fn distance(self, other: Self) -> u32 {
        (self.0 ^ other.0).count_ones()
    }

    /// What `distance` says about two covers.
    #[must_use]
    pub const fn likeness(self, other: Self) -> Likeness {
        let distance = self.distance(other);
        if distance <= Self::SAME_MAX_DISTANCE {
            Likeness::Same
        } else if distance < Self::DIFFERENT_MIN_DISTANCE {
            Likeness::Unsure
        } else {
            Likeness::Different
        }
    }
}

/// What two fingerprints' distance says about the pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Likeness {
    /// The same picture, rescaled or recompressed.
    Same,
    /// Too close to call either way.
    Unsure,
    /// Different pictures.
    Different,
}

/// The fingerprint of an RGB image.
///
/// # Arguments
///
/// * `width`, `height` - The image's size in pixels; both at least one.
/// * `pixels` - `width * height * 3` bytes, row-major RGB.
///
/// # Returns
///
/// The fingerprint; all zeros when `pixels` is shorter than the size says.
#[must_use]
pub fn fingerprint_rgb(width: u32, height: u32, pixels: &[u8]) -> CoverFingerprint {
    let Some(grid) = grey_grid(width, height, pixels) else {
        return CoverFingerprint(0);
    };
    let mut coefficients = [0_i64; KEPT * KEPT];
    for (u, basis_u) in BASIS.iter().enumerate() {
        // The row transform for frequency `u`, down each column.
        let mut column = [0_i64; GRID];
        for (x, sum) in column.iter_mut().enumerate() {
            *sum = (0..GRID).map(|y| basis_u[y] * grid[y][x]).sum();
        }
        for (v, basis_v) in BASIS.iter().enumerate() {
            coefficients[u * KEPT + v] = (0..GRID).map(|x| basis_v[x] * column[x]).sum();
        }
    }
    let mut sorted = coefficients;
    sorted.sort_unstable();
    // Twice the median of 64 values: the sum of the two middle ones.
    let median2 = sorted[KEPT * KEPT / 2 - 1] + sorted[KEPT * KEPT / 2];
    let bits = coefficients
        .iter()
        .enumerate()
        .filter(|(_, coefficient)| 2 * **coefficient > median2)
        .fold(0_u64, |bits, (bit, _)| bits | (1 << bit));
    CoverFingerprint(bits)
}

/// The image reduced to a 32 × 32 grid of luma values (0 to 255 × 1000),
/// each the mean of the pixels its cell covers; a cell of an image smaller
/// than the grid takes the one pixel under it.
///
/// # Returns
///
/// `None` when the size is zero or `pixels` is too short.
fn grey_grid(width: u32, height: u32, pixels: &[u8]) -> Option<[[i64; GRID]; GRID]> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    if width == 0 || height == 0 || pixels.len() < width.checked_mul(height)?.checked_mul(3)? {
        return None;
    }
    let span = |cell: usize, side: usize| {
        let start = cell * side / GRID;
        let end = ((cell + 1) * side / GRID).max(start + 1).min(side);
        (start, end)
    };
    let mut grid = [[0_i64; GRID]; GRID];
    for (row, cells) in grid.iter_mut().enumerate() {
        let (top, bottom) = span(row, height);
        for (column, cell) in cells.iter_mut().enumerate() {
            let (left, right) = span(column, width);
            let mut sum = 0_i64;
            for y in top..bottom {
                let line = &pixels[(y * width + left) * 3..(y * width + right) * 3];
                for [r, g, b] in line.as_chunks::<3>().0 {
                    sum += 299 * i64::from(*r) + 587 * i64::from(*g) + 114 * i64::from(*b);
                }
            }
            let count = i64::try_from((bottom - top) * (right - left)).ok()?;
            *cell = sum / count;
        }
    }
    Some(grid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width × height` RGB image from a function of position.
    fn image(width: u32, height: u32, at: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..height {
            for x in 0..width {
                out.extend_from_slice(&at(x, y));
            }
        }
        out
    }

    /// A picture with structure at several scales.
    fn scene(x: u32, y: u32, width: u32, height: u32) -> [u8; 3] {
        let (fx, fy) = (x * 64 / width, y * 64 / height);
        let disc = (fx as i64 - 24).pow(2) + (fy as i64 - 30).pow(2) < 200;
        let stripe = (fx / 8) % 2 == 0;
        match (disc, stripe) {
            (true, _) => [220, 40, 40],
            (false, true) => [30, 30, 90],
            (false, false) => [240, 230, 200],
        }
    }

    #[test]
    fn the_basis_table_is_the_cosine_basis() {
        for (u, row) in BASIS.iter().enumerate() {
            for (x, value) in row.iter().enumerate() {
                let step = u32::try_from((2 * x + 1) * u).expect("small");
                let exact = 16384.0 * (f64::from(step) * std::f64::consts::PI / 64.0).cos();
                let stored = f64::from(i32::try_from(*value).expect("within 16384"));
                assert!(
                    (stored - exact).abs() <= 0.5,
                    "u {u}, x {x}: {stored} vs {exact}"
                );
            }
        }
    }

    #[test]
    fn a_rescaled_picture_keeps_its_fingerprint_and_another_does_not() {
        let big = fingerprint_rgb(640, 960, &image(640, 960, |x, y| scene(x, y, 640, 960)));
        let small = fingerprint_rgb(213, 320, &image(213, 320, |x, y| scene(x, y, 213, 320)));
        assert_eq!(
            big.likeness(small),
            Likeness::Same,
            "{}",
            big.distance(small)
        );
        let other = fingerprint_rgb(
            640,
            960,
            &image(640, 960, |x, y| scene(639 - x, 959 - y, 640, 960)),
        );
        assert_eq!(
            big.likeness(other),
            Likeness::Different,
            "{}",
            big.distance(other)
        );
    }

    #[test]
    fn a_slight_recolour_keeps_the_fingerprint() {
        let plain = fingerprint_rgb(300, 450, &image(300, 450, |x, y| scene(x, y, 300, 450)));
        let warmer = fingerprint_rgb(
            300,
            450,
            &image(300, 450, |x, y| {
                let [r, g, b] = scene(x, y, 300, 450);
                [r.saturating_add(12), g, b.saturating_sub(10)]
            }),
        );
        assert_eq!(
            plain.likeness(warmer),
            Likeness::Same,
            "{}",
            plain.distance(warmer)
        );
    }

    #[test]
    fn a_fixed_picture_has_fixed_bits() {
        // Pins the bits, so a change to the method shows here.
        let bits = fingerprint_rgb(64, 96, &image(64, 96, |x, y| scene(x, y, 64, 96))).bits();
        assert_eq!(bits, PINNED, "{bits:#018x}");
    }

    /// The fingerprint [`a_fixed_picture_has_fixed_bits`] expects.
    const PINNED: u64 = 0xc6c6_f8f8_2333_cc45;

    #[test]
    fn tiny_and_short_inputs_never_panic() {
        assert_eq!(
            fingerprint_rgb(1, 1, &[10, 20, 30]).bits(),
            fingerprint_rgb(1, 1, &[10, 20, 30]).bits()
        );
        assert_eq!(fingerprint_rgb(4, 4, &[0; 5]), CoverFingerprint(0));
        assert_eq!(fingerprint_rgb(0, 4, &[]), CoverFingerprint(0));
    }

    #[test]
    fn bands_and_storage_round_trip() {
        let print = CoverFingerprint::from_bits(0x0123_4567_89ab_cdef);
        assert_eq!(print.bands(), [0xcdef, 0x89ab, 0x4567, 0x0123]);
        assert_eq!(CoverFingerprint::from_stored(print.to_stored()), print);
        let high = CoverFingerprint::from_bits(u64::MAX);
        assert_eq!(high.to_stored(), -1);
        assert_eq!(CoverFingerprint::from_stored(-1), high);
        // Three bits apart: one band is untouched.
        let near = CoverFingerprint::from_bits(print.bits() ^ 0x0001_0001_0001_0000);
        assert_eq!(print.distance(near), 3);
        assert!(print.bands().iter().zip(near.bands()).any(|(a, b)| *a == b));
    }
}
