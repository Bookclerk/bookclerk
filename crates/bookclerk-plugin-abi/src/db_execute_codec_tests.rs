//! Codec tests for the database DTOs of `bookclerk-plugin-abi-sql`.
//!
//! They round-trip values through the Cap'n Proto codecs in `db_rpc`, which
//! live in this crate, so they moved up from the `db_execute` and
//! `db_handles` test modules when those modules moved down. Bodies are
//! unchanged.

#[allow(clippy::missing_panics_doc)]
mod db_execute {
    use crate::*;

    #[test]
    fn encoded_db_value_len_matches_the_encoding() {
        use crate::{encoded_db_value_bytes, encoded_db_value_len};
        let mut cases = vec![
            DbValue::Null(DbType::Text),
            DbValue::Null(DbType::Bytes),
            DbValue::Boolean(false),
            DbValue::Int64(i64::MIN),
            DbValue::Float64(-0.5),
            DbValue::Text("é🦀".into()),
        ];
        // Every length across several word boundaries, and one past the
        // default 1024-word first segment so the re-encode path is covered.
        for n in (0..70).chain([8191, 8192, 8193, 20_000]) {
            cases.push(DbValue::Text("x".repeat(n)));
            cases.push(DbValue::Bytes(vec![7; n]));
        }
        for v in &cases {
            assert_eq!(
                encoded_db_value_len(v).unwrap(),
                encoded_db_value_bytes(v).unwrap().len(),
                "{v:?}"
            );
        }
        encoded_db_value_len(&DbValue::Text("a\0b".into())).expect_err("TEXT NUL");
    }

    #[test]
    fn capnp_db_value_goldens_roundtrip() {
        use crate::{decode_db_value_bytes, encoded_db_value_bytes};
        let cases = [
            DbValue::Int64(i64::MIN),
            DbValue::Int64(i64::MAX),
            DbValue::Text("b64:AAAA".into()),
            DbValue::Bytes(vec![0, 1, 2]),
            DbValue::Null(DbType::Bytes),
            DbValue::Boolean(true),
        ];
        for v in cases {
            let bytes = encoded_db_value_bytes(&v).unwrap();
            let back = decode_db_value_bytes(&bytes).unwrap();
            assert_eq!(back, v);
        }
        for sample in [
            "汉语",
            "日本語",
            "한국어",
            "𠀀",
            "مرحبا",
            "שלום",
            "नमस्ते",
            "สวัสดี",
            "γειά",
            "привет",
            "🎵🦀",
            "café",
            "cafe\u{0301}",
        ] {
            let v = DbValue::Text(sample.into());
            let back = decode_db_value_bytes(&encoded_db_value_bytes(&v).unwrap()).unwrap();
            assert_eq!(back, v, "{sample}");
        }
        assert_ne!("café".as_bytes(), "cafe\u{0301}".as_bytes());
        encoded_db_value_bytes(&DbValue::Text("a\0b".into())).expect_err("TEXT NUL");
        encoded_db_value_bytes(&DbValue::Bytes(vec![0])).expect("BLOB NUL");
        let text = encoded_db_value_bytes(&DbValue::Text("b64:AAAA".into())).unwrap();
        let blob = encoded_db_value_bytes(&DbValue::Bytes(vec![0, 1, 2])).unwrap();
        assert_ne!(text, blob);
        assert_eq!(
            hex::encode(encoded_db_value_bytes(&DbValue::Int64(i64::MIN)).unwrap()),
            "00000000040000000000000002000100000002000000000000000000000000800000000000000000"
        );
        assert_eq!(
            hex::encode(encoded_db_value_bytes(&DbValue::Int64(i64::MAX)).unwrap()),
            "000000000400000000000000020001000000020000000000ffffffffffffff7f0000000000000000"
        );
        assert_eq!(
            hex::encode(encoded_db_value_bytes(&DbValue::Text("b64:AAAA".into())).unwrap()),
            "0000000006000000000000000200010000000400000000000000000000000000010000004a0000006236343a414141410000000000000000"
        );
        assert_eq!(
            hex::encode(encoded_db_value_bytes(&DbValue::Bytes(vec![0, 1, 2])).unwrap()),
            "0000000005000000000000000200010000000500000000000000000000000000010000001a0000000001020000000000"
        );
        assert_eq!(
            hex::encode(encoded_db_value_bytes(&DbValue::Boolean(true)).unwrap()),
            "00000000040000000000000002000100010001000000000000000000000000000000000000000000"
        );
        assert_eq!(
            hex::encode(encoded_db_value_bytes(&DbValue::Null(DbType::Bytes)).unwrap()),
            "00000000040000000000000002000100050000000000000000000000000000000000000000000000"
        );
    }

    #[test]
    fn execute_request_struct_excludes_host_plan_selectors() {
        let req = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: "abc".into(),
            statements: vec![TypedDbStatement {
                sql: "SELECT 1".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let _ = (
            &req.operation_id,
            &req.request_hash,
            &req.statements,
            req.deadline_unix_ms,
        );
        use crate::{decode_execute_request_bytes, encoded_execute_request_bytes};
        let bytes = encoded_execute_request_bytes(&req).unwrap();
        let back = decode_execute_request_bytes(&bytes).unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn capnp_execute_request_roundtrip() {
        use crate::{decode_execute_request_bytes, encoded_execute_request_bytes};
        let req = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: "abc".into(),
            statements: vec![TypedDbStatement {
                sql: "SELECT ?".into(),
                parameters: vec![
                    DbValue::Int64(i64::MIN),
                    DbValue::Text("b64:not-bytes".into()),
                    DbValue::Bytes(vec![0xff]),
                ],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let bytes = encoded_execute_request_bytes(&req).unwrap();
        let back = decode_execute_request_bytes(&bytes).unwrap();
        assert_eq!(back.operation_id, req.operation_id);
        assert_eq!(back.statements, req.statements);
    }

    #[test]
    fn public_statement_kind_matches_capnp_ordinals() {
        use crate::{decode_execute_request_bytes, encoded_execute_request_bytes};
        // Cap'n `DbStatementKind`: execute@0, select@1, returning@2.
        for kind in [
            DbPlanStatementKind::Execute,
            DbPlanStatementKind::Select,
            DbPlanStatementKind::Returning,
        ] {
            let req = ExecuteRequest {
                operation_id: "op".into(),
                request_hash: String::new(),
                statements: vec![TypedDbStatement {
                    sql: "SELECT 1".into(),
                    parameters: vec![],
                    kind,
                    max_rows: 0,
                    result_selection: DbResultSelection::Rows,
                    parameter_sets: Vec::new(),
                }],
                deadline_unix_ms: 0,
            };
            let bytes = encoded_execute_request_bytes(&req).unwrap();
            let back = decode_execute_request_bytes(&bytes).unwrap();
            assert_eq!(back.statements[0].kind, kind);
        }
        assert_eq!(
            serde_json::to_string(&DbPlanStatementKind::Returning).unwrap(),
            "\"returning\""
        );
    }

    #[test]
    fn decode_execute_request_rejects_multi_segment_messages() {
        use crate::{decode_execute_request_bytes, encoded_execute_request_bytes};
        let req = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: "SELECT 1".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let mut bytes = encoded_execute_request_bytes(&req).unwrap();
        assert_eq!(bytes[0], 0, "fixture must be a single-segment stream");
        bytes[0] = 1;
        let err = decode_execute_request_bytes(&bytes).unwrap_err();
        assert!(err.to_string().contains("multi-segment"), "{err}");
    }

    #[test]
    fn decode_execute_request_rejects_truncated_messages() {
        use crate::decode_execute_request_bytes;
        let err = decode_execute_request_bytes(&[0, 0, 0]).unwrap_err();
        assert!(err.to_string().contains("truncated"), "{err}");
    }

    /// Wire size of one full `books` row page. Search rebuild pages must stay
    /// under `maxResultBytes` on this encoding, not on compact JSON.
    #[test]
    fn books_page_statement_result_wire_size() {
        fn text(value: &str) -> DbValue {
            DbValue::Text(value.to_string())
        }
        let columns = [
            ("id", DbType::Int64),
            ("uuid", DbType::Text),
            ("source", DbType::Text),
            ("account_id", DbType::Text),
            ("product_id", DbType::Text),
            ("asin", DbType::Text),
            ("isbn", DbType::Text),
            ("marketplace", DbType::Text),
            ("title", DbType::Text),
            ("authors", DbType::Text),
            ("narrators", DbType::Text),
            ("series", DbType::Text),
            ("series_index", DbType::Text),
            ("series_asin", DbType::Text),
            ("acquire_status", DbType::Text),
            ("storage_key", DbType::Text),
            ("error_message", DbType::Text),
            ("purchased_at", DbType::Text),
            ("tags", DbType::Text),
            ("rating_overall", DbType::Float64),
            ("rating_performance", DbType::Float64),
            ("rating_story", DbType::Float64),
            ("is_finished", DbType::Int64),
            ("pdf_status", DbType::Text),
            ("pdf_storage_key", DbType::Text),
            ("publisher", DbType::Text),
            ("length_minutes", DbType::Int64),
            ("is_abridged", DbType::Int64),
            ("content_kind", DbType::Text),
            ("categories", DbType::Text),
            ("subtitle", DbType::Text),
            ("published_at", DbType::Text),
            ("description", DbType::Text),
            ("language", DbType::Text),
            ("cover_url", DbType::Text),
            ("subjects", DbType::Text),
            ("enrich_source", DbType::Text),
            ("enrich_confidence", DbType::Float64),
            ("enrich_updated_at", DbType::Text),
            ("created_at", DbType::Text),
            ("updated_at", DbType::Text),
        ];
        let cols: Vec<DbColumn> = columns
            .iter()
            .map(|(name, db_type)| DbColumn {
                name: (*name).to_string(),
                db_type: *db_type,
            })
            .collect();
        let row = DbRow {
            values: vec![
                DbValue::Int64(10_000),
                text("01234567-89ab-cdef-0123-456789abcdef"),
                text("audible"),
                text("envelope-a"),
                text("B09999"),
                text("B09999"),
                DbValue::null(DbType::Text),
                text("us"),
                text("Title 09999"),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                text("not_acquired"),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Float64),
                DbValue::null(DbType::Float64),
                DbValue::null(DbType::Float64),
                DbValue::Int64(0),
                text("not_acquired"),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Int64),
                DbValue::Int64(0),
                text("book"),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Text),
                DbValue::null(DbType::Float64),
                DbValue::null(DbType::Text),
                text("2026-10-01T10:57:53.123456789+00:00"),
                text("2026-10-01T10:57:53.123456789+00:00"),
            ],
        };
        assert_eq!(row.values.len(), cols.len());
        let cap = usize::try_from(FIRST_PARTY_MAX_RESULT_BYTES).unwrap();
        let page64 = StatementResult::from_rows(cols.clone(), vec![row.clone(); 64]).unwrap();
        let bytes64 = crate::encoded_statement_result_bytes(&page64)
            .unwrap()
            .len();
        assert!(
            bytes64 <= cap,
            "64-row books page is {bytes64} bytes; maxResultBytes is {cap}"
        );
        let page256 = StatementResult::from_rows(cols, vec![row; 256]).unwrap();
        let bytes256 = crate::encoded_statement_result_bytes(&page256)
            .unwrap()
            .len();
        assert!(
            bytes256 > cap,
            "256-row books page is {bytes256} bytes and was expected to exceed {cap}"
        );
    }
}

#[allow(clippy::missing_panics_doc)]
mod db_handles {
    use crate::*;

    #[test]
    fn handle_replies_round_trip_and_refuse_bad_ids() {
        let handle = crate::DbUnitHandle {
            id: "txn-1".into(),
            replaces_in_place: false,
        };
        let bytes = crate::encoded_unit_handle_reply_bytes(Ok(handle.clone())).expect("encode");
        assert_eq!(
            crate::decode_unit_handle_reply_bytes(&bytes).expect("decodes"),
            handle
        );
        let bad = crate::encoded_unit_handle_reply_bytes(Ok(crate::DbUnitHandle {
            id: "has space".into(),
            replaces_in_place: false,
        }))
        .expect("encode");
        assert!(crate::decode_unit_handle_reply_bytes(&bad).is_err());
        let refused =
            crate::encoded_unit_handle_reply_bytes(Err(PluginError::transaction_aborted("busy")))
                .expect("encode");
        let err = crate::decode_unit_handle_reply_bytes(&refused).expect_err("refusal");
        assert_eq!(err.code, crate::PluginErrorCode::TransactionAborted);
        assert!(crate::decode_unit_handle_reply_bytes(b"not a message").is_err());
    }
}
