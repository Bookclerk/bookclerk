//! Compare a conditional deletion request with its two unmodified text fields.
use bookclerk_plugin_abi::{
    plugin_capnp::destination::delete_if_match_params, read_delete_if_match,
};

/// Reads a framed message without allocating storage for its declared segments.
///
/// # Errors
///
/// Returns a decoding error if the bytes do not contain a complete Cap’n Proto
/// message within the reader limits.
pub fn wire(
    bytes: &[u8],
) -> capnp::Result<capnp::message::Reader<capnp::serialize::BufferSegments<&[u8]>>> {
    let mut options = capnp::message::ReaderOptions::new();
    // The oracle reads the two fields independently and the decoder reads them again.
    options.traversal_limit_in_words(Some((bytes.len() / 8).saturating_add(16).saturating_mul(6)));
    capnp::serialize::read_message_from_flat_slice(&mut &bytes[..], options)
}

/// Checks validity and exact value preservation through the live request
/// decoder, including the round trip for each accepted request.
pub fn check(bytes: &[u8]) -> bool {
    let Ok(message) = wire(bytes) else {
        return false;
    };
    let Ok(request) = message.get_root::<delete_if_match_params::Reader<'_>>() else {
        return false;
    };
    let field = |value: capnp::Result<capnp::text::Reader<'_>>| {
        value.ok().and_then(|text| {
            std::str::from_utf8(text.as_bytes())
                .ok()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    };
    let expected = field(request.get_key()).zip(field(request.get_etag()));
    let decoded = read_delete_if_match(request).ok();
    assert_eq!(decoded, expected);
    let Some((key, etag)) = decoded else {
        return false;
    };
    let mut copy = capnp::message::Builder::new_default();
    let mut fields = copy.init_root::<delete_if_match_params::Builder<'_>>();
    fields.set_key(key.as_str());
    fields.set_etag(etag.as_str());
    assert_eq!(
        read_delete_if_match(fields.into_reader()).ok(),
        Some((key, etag))
    );
    true
}
