//! Oracle for the `content_coding` fuzz target: a compressed HTTP answer
//! the Rust plugin SDK's socket-proxy client decodes as it streams in
//! (`bookclerk-plugin-sdk::http::content_coding::Decoder`).
//!
//! The origin is outside the library: it picks the coding and every byte
//! of the body, and the network picks where the body splits into chunks.
//! The decoder must give the same answer however the body is split, and
//! that answer must agree with an independent whole-buffer reader
//! (`flate2`'s and `brotli-decompressor`'s `Read` decoders) whenever that
//! reader decodes the whole body.
//!
//! Input layout: one byte choosing the coding (see [`CODINGS`]), one byte
//! of chunk size (`0` is taken as 1), then the encoded body.

use std::io::Read as _;

use bookclerk_plugin_sdk::http::content_coding::Decoder;
use bookclerk_plugin_sdk::http::header::{self, HeaderMap, HeaderValue};

/// The `Content-Encoding` values a case can name.
pub const CODINGS: [&str; 4] = ["gzip", "deflate", "br", "X-Gzip"];

/// Decoded output above which a case is not compared: a body this small
/// that expands further is a compression bomb the reference reader stops
/// on, and the decoder would only spend the fuzzer's memory on it.
pub const MAX_DECODED_BYTES: u64 = 8 * 1024 * 1024;

/// One decoded case.
#[derive(Debug, Clone)]
pub struct Case {
    /// The `Content-Encoding` header value.
    pub coding: &'static str,
    /// Bytes per chunk handed to the decoder.
    pub chunk: usize,
    /// The encoded body.
    pub body: Vec<u8>,
}

/// Reads a case from fuzzer bytes, or `None` when the header is cut short.
#[must_use]
pub fn decode(data: &[u8]) -> Option<Case> {
    let (&coding, rest) = data.split_first()?;
    let (&chunk, body) = rest.split_first()?;
    Some(Case {
        coding: CODINGS[usize::from(coding) % CODINGS.len()],
        chunk: usize::from(chunk.max(1)),
        body: body.to_vec(),
    })
}

/// The SDK decoder's answer with the body fed `chunk` bytes at a time: the
/// decoded bytes, or `None` when any chunk or the end fails to decode.
#[must_use]
// Every entry of `CODINGS` is a valid header value the decoder handles; a
// failure here is the oracle's own table being wrong.
#[allow(clippy::expect_used)]
pub fn actual(coding: &str, body: &[u8], chunk: usize) -> Option<Vec<u8>> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_ENCODING,
        HeaderValue::from_str(coding).expect("a listed coding is a header value"),
    );
    let mut decoder = Decoder::for_headers(&headers).expect("every listed coding decodes");
    let mut out = Vec::new();
    for piece in body.chunks(chunk.max(1)) {
        out.extend_from_slice(&decoder.feed(piece).ok()?);
    }
    out.extend_from_slice(&decoder.finish().ok()?);
    Some(out)
}

/// What the whole-buffer reader makes of the body: `Some((output, used))`
/// with how many body bytes it consumed, or `None` when it fails. Output
/// past [`MAX_DECODED_BYTES`] is cut off there.
#[must_use]
pub fn reference(coding: &str, body: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut input = body;
    let mut out = Vec::new();
    let read = match coding.to_ascii_lowercase().as_str() {
        "gzip" | "x-gzip" => flate2::bufread::MultiGzDecoder::new(&mut input)
            .take(MAX_DECODED_BYTES + 1)
            .read_to_end(&mut out),
        "deflate" => flate2::bufread::ZlibDecoder::new(&mut input)
            .take(MAX_DECODED_BYTES + 1)
            .read_to_end(&mut out),
        _ => brotli_decompressor::Decompressor::new(&mut input, 4096)
            .take(MAX_DECODED_BYTES + 1)
            .read_to_end(&mut out),
    };
    read.ok()?;
    Some((out, body.len() - input.len()))
}

/// Holds the decoder to the oracle for one input.
///
/// # Panics
///
/// When chunking changes the answer, or the decoder disagrees with a
/// reader that decoded the whole body.
pub fn check(data: &[u8]) {
    let Some(case) = decode(data) else {
        return;
    };
    let reference = reference(case.coding, &case.body);
    if reference
        .as_ref()
        .is_some_and(|(out, _)| out.len() as u64 > MAX_DECODED_BYTES)
    {
        return;
    }
    let whole = actual(case.coding, &case.body, case.body.len());
    let split = actual(case.coding, &case.body, case.chunk);
    assert_eq!(
        whole, split,
        "{}: the answer changed when the body came in {}-byte chunks",
        case.coding, case.chunk
    );
    // A gzip or zlib reader that used every byte of the body read the whole
    // answer. Brotli's reader buffers ahead, so for `br` the two are only
    // held to the same bytes when both decode.
    if let Some((out, used)) = reference {
        if case.coding == "br" {
            if let Some(whole) = &whole {
                assert_eq!(
                    whole, &out,
                    "br: the decoder disagrees with the whole-buffer reader"
                );
            }
        } else if used == case.body.len() {
            assert_eq!(
                whole.as_deref(),
                Some(out.as_slice()),
                "{}: the decoder disagrees with the whole-buffer reader",
                case.coding
            );
        }
    }
}
