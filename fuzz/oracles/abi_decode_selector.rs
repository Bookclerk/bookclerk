//! The selector at the front of an `abi_decode` or `abi_roundtrip` input,
//! shared by the fuzz targets and the `bookclerk-plugin-abi` corpus replay test.
//!
//! `abi_decode` drives more decoders than one byte can name. A first byte
//! below [`EXTENDED`] is the selector itself; [`EXTENDED`] adds the byte
//! after it, so selectors run from 0 to 510 and every input whose first byte
//! is below [`EXTENDED`] keeps the meaning it had with a one-byte selector.

/// First byte that says a second selector byte follows.
pub const EXTENDED: u8 = u8::MAX;

/// Splits a fuzz input into its decoder selector and the message.
///
/// # Returns
///
/// The selector and the bytes after it, or `None` when the input ends inside
/// the selector.
pub fn split(data: &[u8]) -> Option<(u16, &[u8])> {
    match data.split_first()? {
        (&EXTENDED, rest) => {
            let (&more, message) = rest.split_first()?;
            Some((u16::from(EXTENDED) + u16::from(more), message))
        }
        (&selector, message) => Some((u16::from(selector), message)),
    }
}
