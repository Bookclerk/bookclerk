//! Shared oracle for the `metadata_editions_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `MetadataProvider.editions` reply a metadata guest could
//! return, framed with the request it answers. Byte 0 picks how many of four
//! fixed ISBNs the host asked about (`byte % 5`), byte 1 whether it asked for
//! audio editions only (odd) or any carrier (even), and the rest is the
//! unpacked `MetadataEditions` message. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_metadata_editions`] accepts the reply exactly when the
//!   independent restatement below finds every rule kept;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_metadata_editions_bytes, encode_metadata_editions_bytes, validate_metadata_editions,
    Identifier, IdentifierScheme, MediaKind, MetadataEditionGroup, MetadataEditions,
    MetadataEditionsParams, MAX_METADATA_GROUP_EDITIONS, MAX_METADATA_GROUP_IDENTIFIERS,
};

/// Largest input worth decoding; real replies at every cap are far smaller.
pub const MAX_INPUT_BYTES: usize = 512 * 1024;

/// The ISBNs a request may name, in order.
pub const ASKED: [&str; 4] = [
    "9780593135204",
    "9780593135211",
    "9780441172719",
    "9780571364893",
];

/// The request byte 0 and byte 1 describe.
///
/// # Arguments
///
/// * `count` - Byte 0: how many of [`ASKED`] the host named (`count % 5`).
/// * `audio_only` - Byte 1: odd asks for audio editions only.
#[must_use]
pub fn request(count: u8, audio_only: u8) -> MetadataEditionsParams {
    MetadataEditionsParams {
        identifiers: ASKED
            .iter()
            .take(usize::from(count % 5))
            .map(|value| Identifier {
                scheme: IdentifierScheme::Isbn,
                value: (*value).into(),
                marketplace: None,
            })
            .collect(),
        media_kinds: if audio_only % 2 == 1 {
            vec![MediaKind::Audio]
        } else {
            Vec::new()
        },
        credential: Default::default(),
    }
}

/// One identifier restated: a trimmed value of 1 to 193 bytes and a
/// marketplace of at most 64 bytes, neither holding a control character.
fn identifier_kept(id: &Identifier) -> bool {
    let value = id.value.trim();
    !value.is_empty()
        && value.len() <= 193
        && value.chars().all(|c| !c.is_control())
        && id
            .marketplace
            .as_ref()
            .is_none_or(|m| m.len() <= 64 && m.chars().all(|c| !c.is_control()))
}

/// An identifier list restated: short enough, every entry kept.
fn identifiers_kept(ids: &[Identifier]) -> bool {
    ids.len() <= MAX_METADATA_GROUP_IDENTIFIERS && ids.iter().all(identifier_kept)
}

/// One group restated against the request.
fn group_kept(group: &MetadataEditionGroup, params: &MetadataEditionsParams) -> bool {
    let carrier_ok = |kind: MediaKind| {
        kind != MediaKind::Unspecified
            && (params.media_kinds.is_empty() || params.media_kinds.contains(&kind))
    };
    params.identifiers.contains(&group.identifier)
        && identifiers_kept(&group.work_identifiers)
        && group.editions.len() <= MAX_METADATA_GROUP_EDITIONS
        && group.editions.iter().all(|edition| {
            carrier_ok(edition.media_kind)
                && !edition.identifiers.is_empty()
                && identifiers_kept(&edition.identifiers)
                && edition
                    .rating_overall
                    .is_none_or(|rating| !rating.is_nan() && !rating.is_infinite())
        })
        && identifiers_kept(&group.other_identifiers)
}

/// The reply's rules restated: no more groups than identifiers asked
/// about, each group kept, no asked identifier answered twice.
fn reply_kept(reply: &MetadataEditions, params: &MetadataEditionsParams) -> bool {
    reply.groups.len() <= params.identifiers.len()
        && reply.groups.iter().all(|g| group_kept(g, params))
        && (0..reply.groups.len()).all(|i| {
            reply.groups[i + 1..]
                .iter()
                .all(|later| later.identifier != reply.groups[i].identifier)
        })
}

/// Checks one framed input against the invariants above.
///
/// # Panics
///
/// When validation disagrees with the restatement, or an accepted reply
/// does not survive a round trip.
// Fuzz oracle: a failed re-encode of an accepted reply is the finding.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    let [count, audio_only, message @ ..] = data else {
        return;
    };
    if message.len() > MAX_INPUT_BYTES {
        return;
    }
    let params = request(*count, *audio_only);
    let Ok(reply) = decode_metadata_editions_bytes(message) else {
        return;
    };
    let accepted = validate_metadata_editions(&reply, &params).is_ok();
    assert_eq!(
        accepted,
        reply_kept(&reply, &params),
        "validate_metadata_editions disagrees with the restated rules"
    );
    if accepted {
        let bytes = encode_metadata_editions_bytes(&reply).expect("re-encode");
        let again = decode_metadata_editions_bytes(&bytes).expect("decode re-encoded");
        assert_eq!(again, reply, "round trip changed the reply");
        assert!(validate_metadata_editions(&again, &params).is_ok());
    }
}
