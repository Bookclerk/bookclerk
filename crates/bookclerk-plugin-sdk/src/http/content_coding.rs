//! Decoding of compressed response bodies on the socket-proxy path.
//!
//! The ambient path gets this from reqwest; the proxied path speaks hyper
//! directly, so it asks for [`ACCEPT_ENCODING`] codings itself and decodes
//! each body chunk as it arrives. Only codings a pure-Rust decoder handles
//! are offered (`gzip`, `deflate`, `br`); an answer in any other coding is
//! left as the origin sent it, with its `Content-Encoding` intact.
//!
//! The body is the origin's, so this is an untrusted-input boundary: the
//! `content_coding` fuzz target checks [`Decoder`] against whole-buffer
//! readers (`fuzz/oracles/content_coding.rs`).

use std::io::Write as _;

use bytes::Bytes;

use super::header::{self, HeaderMap};

/// The `Accept-Encoding` the proxied client sends when the caller set none.
pub const ACCEPT_ENCODING: &str = "gzip, deflate, br";

/// Bytes of decoded output the brotli writer buffers between flushes.
const BROTLI_BUFFER_BYTES: usize = 8 * 1024;

/// A streaming decoder for one supported content coding. Each writes its
/// output into a `Vec` that [`Decoder::feed`] and [`Decoder::finish`] drain.
pub enum Decoder {
    /// `gzip` / `x-gzip` (RFC 1952), every member of a multi-member stream.
    Gzip(flate2::write::MultiGzDecoder<Vec<u8>>),
    /// `deflate`, which HTTP defines as the zlib format (RFC 1950).
    Deflate(flate2::write::ZlibDecoder<Vec<u8>>),
    /// `br` (RFC 7932).
    Brotli(Box<brotli_decompressor::DecompressorWriter<Vec<u8>>>),
}

impl Decoder {
    /// The decoder for a response's `Content-Encoding`, or `None` when the
    /// body is not encoded or uses a coding this module does not decode
    /// (several stacked codings included).
    ///
    /// # Arguments
    ///
    /// * `headers` - The response headers.
    pub fn for_headers(headers: &HeaderMap) -> Option<Self> {
        let mut codings = headers
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .flat_map(|value| value.to_str().unwrap_or("\u{0}").split(','))
            .map(|coding| coding.trim().to_ascii_lowercase())
            .filter(|coding| !coding.is_empty() && coding != "identity");
        let coding = codings.next()?;
        if codings.next().is_some() {
            return None;
        }
        match coding.as_str() {
            "gzip" | "x-gzip" => Some(Self::Gzip(flate2::write::MultiGzDecoder::new(Vec::new()))),
            "deflate" => Some(Self::Deflate(flate2::write::ZlibDecoder::new(Vec::new()))),
            "br" => Some(Self::Brotli(Box::new(
                brotli_decompressor::DecompressorWriter::new(Vec::new(), BROTLI_BUFFER_BYTES),
            ))),
            _ => None,
        }
    }

    /// Decodes one chunk of the encoded body and returns the output it
    /// produced so far (possibly empty).
    ///
    /// # Errors
    ///
    /// Returns when the chunk is not valid data for the coding.
    pub fn feed(&mut self, chunk: &[u8]) -> std::io::Result<Bytes> {
        match self {
            Self::Gzip(decoder) => {
                decoder.write_all(chunk)?;
                Ok(take(decoder.get_mut()))
            }
            Self::Deflate(decoder) => {
                decoder.write_all(chunk)?;
                Ok(take(decoder.get_mut()))
            }
            Self::Brotli(decoder) => {
                decoder.write_all(chunk)?;
                Ok(take(decoder.get_mut()))
            }
        }
    }

    /// Ends the stream and returns the decoded output still held back.
    ///
    /// # Errors
    ///
    /// Returns when the encoded body stopped before its end.
    pub fn finish(&mut self) -> std::io::Result<Bytes> {
        match self {
            Self::Gzip(decoder) => {
                decoder.try_finish()?;
                Ok(take(decoder.get_mut()))
            }
            Self::Deflate(decoder) => {
                decoder.try_finish()?;
                Ok(take(decoder.get_mut()))
            }
            Self::Brotli(decoder) => {
                decoder.close()?;
                Ok(take(decoder.get_mut()))
            }
        }
    }
}

/// Moves the decoded bytes out of a decoder's output buffer.
///
/// # Arguments
///
/// * `out` - The decoder's output buffer, left empty.
fn take(out: &mut Vec<u8>) -> Bytes {
    Bytes::from(std::mem::take(out))
}

/// Drops the headers a decoded body no longer matches: its coding and its
/// encoded length.
///
/// # Arguments
///
/// * `headers` - The response headers, changed in place.
pub fn strip_encoding_headers(headers: &mut HeaderMap) {
    headers.remove(header::CONTENT_ENCODING);
    headers.remove(header::CONTENT_LENGTH);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::header::HeaderValue;

    fn headers(coding: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_str(coding).unwrap(),
        );
        headers
    }

    fn decode_in_pieces(coding: &str, encoded: &[u8], piece: usize) -> Vec<u8> {
        let mut decoder = Decoder::for_headers(&headers(coding)).unwrap();
        let mut out = Vec::new();
        for chunk in encoded.chunks(piece) {
            out.extend_from_slice(&decoder.feed(chunk).unwrap());
        }
        out.extend_from_slice(&decoder.finish().unwrap());
        out
    }

    fn page() -> Vec<u8> {
        "<!doctype html><title>Sign in</title>"
            .repeat(500)
            .into_bytes()
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decodes_gzip_and_deflate_across_chunk_boundaries() {
        let page = page();
        let gz = gzip(&page);
        for piece in [1, 7, 4096, gz.len()] {
            assert_eq!(decode_in_pieces("gzip", &gz, piece), page);
            assert_eq!(decode_in_pieces(" X-GZIP ", &gz, piece), page);
        }
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        zlib.write_all(&page).unwrap();
        let zlib = zlib.finish().unwrap();
        assert_eq!(decode_in_pieces("deflate", &zlib, 13), page);
    }

    #[test]
    fn decodes_every_gzip_member() {
        let mut both = gzip(b"first ");
        both.extend_from_slice(&gzip(b"second"));
        assert_eq!(decode_in_pieces("gzip", &both, 5), b"first second");
    }

    #[test]
    fn decodes_brotli() {
        // `hello` compressed with brotli quality 11.
        let encoded = [0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03];
        assert_eq!(decode_in_pieces("br", &encoded, 1), b"hello");
        assert_eq!(decode_in_pieces("br", &encoded, encoded.len()), b"hello");
    }

    #[test]
    fn refuses_corrupt_and_truncated_bodies() {
        let mut decoder = Decoder::for_headers(&headers("gzip")).unwrap();
        assert!(decoder
            .feed(b"\x1f\x8b\x08\x00not really gzip at all")
            .is_err());
        let gz = gzip(&page());
        let mut decoder = Decoder::for_headers(&headers("gzip")).unwrap();
        decoder.feed(&gz[..gz.len() / 2]).unwrap();
        assert!(decoder.finish().is_err());
        let mut decoder = Decoder::for_headers(&headers("br")).unwrap();
        decoder.feed(&[0x0b, 0x02, 0x80, 0x68]).unwrap();
        assert!(decoder.finish().is_err());
    }

    #[test]
    fn leaves_plain_unknown_and_stacked_codings_alone() {
        assert!(Decoder::for_headers(&HeaderMap::new()).is_none());
        assert!(Decoder::for_headers(&headers("identity")).is_none());
        assert!(Decoder::for_headers(&headers("zstd")).is_none());
        assert!(Decoder::for_headers(&headers("gzip, br")).is_none());
        assert!(Decoder::for_headers(&headers("identity, gzip")).is_some());
    }

    #[test]
    fn strips_the_encoded_framing() {
        let mut headers = headers("gzip");
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("12"));
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
        strip_encoding_headers(&mut headers);
        assert!(headers.get(header::CONTENT_ENCODING).is_none());
        assert!(headers.get(header::CONTENT_LENGTH).is_none());
        assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "text/html");
    }
}
