//! Evidence checks and the review flag they raise, under every database
//! profile.

use super::*;
use crate::test_support::{sqlite::memory, Profile};

/// A library holding one title; answers its edition.
async fn edition(store: &LibraryStore, asin: &str) -> String {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = crate::NewBook::minimal(asin, "acct", "us", format!("Title {asin}"));
    let record = store.upsert_book(&book).await.unwrap();
    store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .expect("a held title has an edition")
}

#[tokio::test]
async fn a_mismatch_flags_its_edition_until_reviewed() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let first = edition(&store, "B000000001").await;
        let delivery = EvidenceSource::Delivery("audible-B000000001".into());
        store
            .record_evidence_check(
                &first,
                &delivery,
                EvidenceVerdict::Mismatch,
                &[
                    MismatchReason::Cover,
                    MismatchReason::Runtime,
                    MismatchReason::Cover,
                ],
            )
            .await
            .unwrap();
        let checks = store.evidence_checks(&first).await.unwrap();
        assert_eq!(checks.len(), 1, "{profile:?}");
        assert_eq!(
            checks[0].reasons,
            vec![MismatchReason::Runtime, MismatchReason::Cover],
            "stored once each, in order"
        );
        assert!(checks[0].needs_review());
        let flagged = store.evidence_checks_needing_review(10).await.unwrap();
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].edition_id, first);

        assert_eq!(store.mark_evidence_reviewed(&first, None).await.unwrap(), 1);
        assert!(store
            .evidence_checks_needing_review(10)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(store.mark_evidence_reviewed(&first, None).await.unwrap(), 0);

        // The same finding again keeps the review.
        store
            .record_evidence_check(
                &first,
                &delivery,
                EvidenceVerdict::Mismatch,
                &[MismatchReason::Runtime, MismatchReason::Cover],
            )
            .await
            .unwrap();
        assert!(store
            .evidence_checks_needing_review(10)
            .await
            .unwrap()
            .is_empty());
        // A new finding flags the edition again.
        store
            .record_evidence_check(
                &first,
                &delivery,
                EvidenceVerdict::Mismatch,
                &[MismatchReason::Language],
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .evidence_checks_needing_review(10)
                .await
                .unwrap()
                .len(),
            1
        );
        // A consistent check stores no reasons and flags nothing.
        store
            .record_evidence_check(
                &first,
                &delivery,
                EvidenceVerdict::Consistent,
                &[MismatchReason::Language],
            )
            .await
            .unwrap();
        let checks = store.evidence_checks(&first).await.unwrap();
        assert_eq!(checks[0].verdict, EvidenceVerdict::Consistent);
        assert!(checks[0].reasons.is_empty());
        assert!(!checks[0].needs_review());
    }
}

#[tokio::test]
async fn sources_are_kept_apart_and_bad_input_refused() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let first = edition(&store, "B000000002").await;
        for source in [
            EvidenceSource::Delivery("libro-1".into()),
            EvidenceSource::Upload("batch-1".into()),
        ] {
            store
                .record_evidence_check(&first, &source, EvidenceVerdict::Inconclusive, &[])
                .await
                .unwrap();
        }
        assert_eq!(store.evidence_checks(&first).await.unwrap().len(), 2);
        let empty = EvidenceSource::Upload(String::new());
        assert!(matches!(
            store
                .record_evidence_check(&first, &empty, EvidenceVerdict::Consistent, &[])
                .await,
            Err(LibraryError::Invalid(_))
        ));
        let long = EvidenceSource::Upload("x".repeat(MAX_EVIDENCE_SOURCE_ID_BYTES + 1));
        assert!(store
            .record_evidence_check(&first, &long, EvidenceVerdict::Consistent, &[])
            .await
            .is_err());
        assert!(matches!(
            store
                .record_evidence_check(
                    "no-such-edition",
                    &EvidenceSource::Upload("b".into()),
                    EvidenceVerdict::Consistent,
                    &[],
                )
                .await,
            Err(LibraryError::NotFound { .. })
        ));
        for verdict in EvidenceVerdict::ALL {
            assert_eq!(EvidenceVerdict::parse(verdict.as_str()), Some(verdict));
        }
        for reason in MismatchReason::ALL {
            assert_eq!(MismatchReason::parse(reason.as_str()), Some(reason));
        }
    }
}

#[tokio::test]
async fn an_embedded_cover_is_claimed_once_per_source() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let first = edition(&store, "B000000003").await;
        let a: String = std::iter::repeat_n('a', 64).collect();
        let b: String = std::iter::repeat_n('b', 64).collect();
        store
            .record_embedded_cover(&first, "delivery-1", &a)
            .await
            .unwrap();
        store
            .record_embedded_cover(&first, "delivery-1", &a)
            .await
            .unwrap();
        store
            .record_embedded_cover(&first, "upload-2", &b)
            .await
            .unwrap();
        let covers = store.embedded_covers(&first).await.unwrap();
        assert_eq!(
            covers,
            vec![
                ("upload-2".to_owned(), b.clone()),
                ("delivery-1".to_owned(), a.clone())
            ],
            "{profile:?}"
        );
        // A new picture from the same source replaces the old one.
        store
            .record_embedded_cover(&first, "delivery-1", &b)
            .await
            .unwrap();
        let covers = store.embedded_covers(&first).await.unwrap();
        assert_eq!(covers.len(), 2);
        assert_eq!(covers[0], ("delivery-1".to_owned(), b.clone()));
        assert!(store
            .record_embedded_cover(&first, "delivery-1", "ABC")
            .await
            .is_err());
        assert!(store.record_embedded_cover(&first, "", &a).await.is_err());
    }
}
