//! Cover fingerprints and the addresses that served them, under every
//! database profile.

use super::*;
use crate::test_support::{sqlite::memory, Profile};

/// A lowercase hex digest made of one repeated hex digit.
fn digest(digit: char) -> String {
    std::iter::repeat_n(digit, 64).collect()
}

/// A fingerprint of `bits` on a 500 × 750 image.
fn print(bits: u64) -> CoverPrint {
    CoverPrint {
        fingerprint: bits,
        width: 500,
        height: 750,
    }
}

#[tokio::test]
async fn a_fingerprint_is_kept_once_and_found_by_address() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let high = print(u64::MAX - 5);
        store
            .record_cover_fingerprint(&digest('a'), high, Some(&digest('1')))
            .await
            .unwrap();
        assert_eq!(
            store.cover_fingerprint(&digest('a')).await.unwrap(),
            Some(high)
        );
        // A second record of the same image keeps the first.
        store
            .record_cover_fingerprint(&digest('a'), print(7), None)
            .await
            .unwrap();
        assert_eq!(
            store.cover_fingerprint(&digest('a')).await.unwrap(),
            Some(high)
        );
        assert_eq!(
            store.cover_fingerprint_for_url(&digest('1')).await.unwrap(),
            Some((digest('a'), high))
        );
        // The address now serves another image.
        store
            .record_cover_fingerprint(&digest('b'), print(9), Some(&digest('1')))
            .await
            .unwrap();
        assert_eq!(
            store.cover_fingerprint_for_url(&digest('1')).await.unwrap(),
            Some((digest('b'), print(9)))
        );
        assert_eq!(
            store.cover_fingerprint_for_url(&digest('2')).await.unwrap(),
            None
        );
        assert_eq!(store.cover_fingerprint(&digest('c')).await.unwrap(), None);
    }
}

#[tokio::test]
async fn a_backfill_never_moves_an_address_already_linked() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        store
            .record_cover_fingerprint(&digest('b'), print(9), Some(&digest('1')))
            .await
            .unwrap();
        // An older cached copy of the same address arrives later.
        store
            .record_cover_fingerprint_if_unlinked(&digest('a'), print(7), &digest('1'))
            .await
            .unwrap();
        assert_eq!(
            store.cover_fingerprint_for_url(&digest('1')).await.unwrap(),
            Some((digest('b'), print(9)))
        );
        assert_eq!(
            store.cover_fingerprint(&digest('a')).await.unwrap(),
            Some(print(7)),
            "the image is still recorded"
        );
        // An address with no image yet takes it.
        store
            .record_cover_fingerprint_if_unlinked(&digest('a'), print(7), &digest('2'))
            .await
            .unwrap();
        assert_eq!(
            store.cover_fingerprint_for_url(&digest('2')).await.unwrap(),
            Some((digest('a'), print(7)))
        );
    }
}

#[tokio::test]
async fn near_fingerprints_come_from_a_shared_band_nearest_first() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let base = 0x1234_5678_9abc_def0_u64;
        // Three bits off, in three different bands.
        let near = base ^ 0x0001_0001_0001_0000;
        // One bit off.
        let nearer = base ^ 0x8000_0000_0000_0000;
        // Shares band 0, but every other band differs widely.
        let far = (base & 0xffff) | 0xffff_ffff_ffff_0000;
        // Shares no band.
        let unrelated = !base;
        for (digit, bits) in [('a', near), ('b', nearer), ('c', far), ('d', unrelated)] {
            store
                .record_cover_fingerprint(&digest(digit), print(bits), None)
                .await
                .unwrap();
        }
        let found = store.near_cover_fingerprints(base, 8).await.unwrap();
        assert!(found.complete);
        let found: Vec<(String, u32)> = found
            .covers
            .into_iter()
            .map(|near| (near.image_sha256, near.distance))
            .collect();
        assert_eq!(found, vec![(digest('b'), 1), (digest('a'), 3)]);
        let all = store.near_cover_fingerprints(base, 64).await.unwrap();
        assert_eq!(all.covers.len(), 3, "the unrelated hash shares no band");
    }
}

#[tokio::test]
async fn a_close_image_is_found_past_a_full_page_of_far_ones() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let base = 0x1234_5678_9abc_def0_u64;
    let far = (base & 0xffff) | 0xffff_ffff_ffff_0000;
    let page = usize::try_from(MAX_COVER_CANDIDATES).unwrap();
    // More far images sharing band 0 than one page holds, all ordered
    // before the exact match.
    for index in 0..=page {
        store
            .record_cover_fingerprint(&format!("{index:064x}"), print(far), None)
            .await
            .unwrap();
    }
    store
        .record_cover_fingerprint(&digest('f'), print(base), None)
        .await
        .unwrap();
    let found = store.near_cover_fingerprints(base, 3).await.unwrap();
    assert!(found.complete);
    assert_eq!(found.covers.len(), 1);
    assert_eq!(found.covers[0].image_sha256, digest('f'));
    assert_eq!(found.covers[0].distance, 0);
}

#[tokio::test]
async fn bad_digests_and_empty_images_are_refused() {
    let store = memory(Profile::ALL[0]).await.into_store();
    for (image, url) in [
        ("A".repeat(64), None),
        ("a".repeat(63), None),
        (digest('a'), Some("not a digest".to_owned())),
    ] {
        assert!(matches!(
            store
                .record_cover_fingerprint(&image, print(1), url.as_deref())
                .await,
            Err(LibraryError::Invalid(_))
        ));
    }
    let empty = CoverPrint {
        fingerprint: 1,
        width: 0,
        height: 10,
    };
    assert!(matches!(
        store
            .record_cover_fingerprint(&digest('a'), empty, None)
            .await,
        Err(LibraryError::Invalid(_))
    ));
}
