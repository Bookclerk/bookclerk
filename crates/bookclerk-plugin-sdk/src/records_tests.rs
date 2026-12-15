//! The shared `records-formats.json` cases and the helpers' edges.

use super::*;

/// The shared fixture, checked in every SDK.
const FIXTURE: &str =
    include_str!("../../bookclerk-plugin-abi/fixtures/observability/records-formats.json");

/// `value` with every number as an `f64`, so `1700000000` and
/// `1700000000.0` compare equal as they do in JavaScript and Python.
fn normalized(value: &Value) -> Value {
    match value {
        Value::Number(n) => n
            .as_f64()
            .and_then(Number::from_f64)
            .map_or(Value::Null, Value::Number),
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), normalized(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The fixture's documents as written, so attributes keep their order.
fn documents() -> Vec<&'static str> {
    /// One case, its document unread.
    #[derive(serde::Deserialize)]
    struct Case<'a> {
        /// The records document.
        #[serde(borrow)]
        document: &'a RawValue,
    }
    /// The fixture file.
    #[derive(serde::Deserialize)]
    struct Fixture<'a> {
        /// Its cases.
        #[serde(borrow)]
        cases: Vec<Case<'a>>,
    }
    let fixture: Fixture<'static> = serde_json::from_str(FIXTURE).unwrap();
    fixture
        .cases
        .into_iter()
        .map(|c| c.document.get())
        .collect()
}

/// JSON bytes of `value`.
fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn every_sdk_formats_the_shared_cases_alike() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for (case, document) in fixture["cases"].as_array().unwrap().iter().zip(documents()) {
        let name = case["name"].as_str().unwrap();
        let doc = parse_records(document.as_bytes()).unwrap();
        let options = &case["options"];
        let expected = &case["expected"];
        let loki = LokiOptions {
            labels: options["loki"]["labels"]
                .as_array()
                .map(|l| l.iter().map(|v| v.as_str().unwrap().to_string()).collect())
                .unwrap_or_default(),
            structured_metadata: options["loki"]["structuredMetadata"]
                .as_bool()
                .unwrap_or(true),
        };
        assert_eq!(
            normalized(&loki_push(&doc, &loki)),
            normalized(&expected["loki"]),
            "{name}"
        );
        let text = |v: &Value| v.as_str().map(str::to_string);
        let hec = HecOptions {
            index: text(&options["hec"]["index"]),
            host: text(&options["hec"]["host"]),
            source: text(&options["hec"]["source"]),
            sourcetype: text(&options["hec"]["sourcetype"]),
        };
        assert_eq!(
            normalized(&Value::Array(hec_events(&doc, &hec))),
            normalized(&expected["hec"]),
            "{name}"
        );
        let s = &options["syslog"];
        let syslog = SyslogOptions {
            facility: s["facility"]
                .as_u64()
                .map_or(1, |f| u8::try_from(f).unwrap()),
            hostname: text(&s["hostname"]),
            app_name: text(&s["appName"]),
            msgid: text(&s["msgid"]),
            structured_data_id: text(&s["structuredDataId"])
                .unwrap_or_else(|| SYSLOG_DEFAULT_SD_ID.into()),
            bom: s["bom"].as_bool().unwrap_or(false),
            max_bytes: s["maxBytes"]
                .as_u64()
                .map_or(SYSLOG_DEFAULT_MAX_BYTES, |m| usize::try_from(m).unwrap()),
        };
        let lines: Vec<Value> = doc
            .records
            .iter()
            .map(|r| Value::String(syslog_line(r, &doc.resource, &syslog).unwrap()))
            .collect();
        assert_eq!(Value::Array(lines), expected["syslog"], "{name}");
        let gelf = GelfOptions {
            host: text(&options["gelf"]["host"]),
        };
        let messages: Vec<Value> = doc
            .records
            .iter()
            .map(|r| gelf_message(r, &doc.resource, &gelf))
            .collect();
        assert_eq!(
            normalized(&Value::Array(messages)),
            normalized(&expected["gelf"]),
            "{name}"
        );
    }
}

#[test]
fn bodies_that_are_not_records_documents_are_refused() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let record = fixture["cases"][0]["document"]["records"][0].clone();
    let with = |key: &str, value: Value| {
        let mut r = record.clone();
        r[key] = value;
        bytes(&json!({"resource": {}, "records": [r]}))
    };
    let mut bodiless = record.clone();
    bodiless.as_object_mut().unwrap().remove("body");
    let cap = usize::try_from(MAX_OBSERVABILITY_BATCH_BYTES).unwrap();
    for bad in [
        b"not json".to_vec(),
        bytes(&json!([])),
        bytes(&json!({"resource": [], "records": []})),
        bytes(&json!({"resource": {}, "records": {}})),
        with("timeUnixNano", json!(5)),
        with("timeUnixNano", json!("-1")),
        with("timeUnixNano", json!("18446744073709551616")),
        with("severityNumber", json!(1.5)),
        with("severityNumber", json!(true)),
        with("attributes", json!([])),
        with("traceId", json!(1)),
        with("scope", Value::Null),
        bytes(&json!({"resource": {}, "records": [bodiless]})),
        bytes(&json!({"resource": {}, "records": [1]})),
        vec![b' '; cap + 1],
    ] {
        assert!(
            matches!(parse_records(&bad), Err(RecordsError::Body(_))),
            "{}",
            String::from_utf8_lossy(&bad[..bad.len().min(200)])
        );
    }
    // A whole float severity reads as JavaScript and Python read it.
    let doc = parse_records(&with("severityNumber", json!(13.0))).unwrap();
    assert_eq!(doc.records[0].severity_number, 13);
}

#[test]
fn repeated_attributes_keep_the_last_value_at_the_first_place() {
    let body = br#"{"resource":{},"records":[{"timeUnixNano":"1","observedTimeUnixNano":"1",
        "severityNumber":9,"severityText":"","body":"x","scope":"s",
        "attributes":{"b":"1","a":"2","b":"3"}}]}"#;
    let doc = parse_records(body).unwrap();
    assert_eq!(
        doc.records[0].attributes.0,
        vec![("b".into(), json!("3")), ("a".into(), json!("2"))]
    );
}

#[test]
fn helpers_frame_limit_and_name() {
    assert_eq!(syslog_frame("é ok"), "5 é ok".as_bytes());
    assert_eq!(
        hec_body(&[json!({"a": 1}), json!({"b": 2})]),
        "{\"a\":1}\n{\"b\":2}"
    );
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let doc = parse_records(&bytes(&fixture["cases"][0]["document"])).unwrap();
    let record = &doc.records[0];
    let empty = Attributes::default();
    let options = |facility, max_bytes| SyslogOptions {
        facility,
        max_bytes,
        ..SyslogOptions::default()
    };
    assert!(syslog_line(record, &empty, &options(24, 8192)).is_err());
    assert!(syslog_line(record, &empty, &options(1, 100)).is_err());
    let mut wide = record.clone();
    wide.attributes = Attributes(
        (0..40)
            .map(|n| (format!("k{n}"), json!("v".repeat(20))))
            .collect(),
    );
    let line = syslog_line(&wide, &empty, &options(1, 480)).unwrap();
    assert!(line.contains(" - - - - - "), "{line}");
    assert!(line.len() <= 480);
    assert_eq!(
        [0, 1, 5, 9, 13, 17, 21, 24].map(syslog_severity),
        [6, 7, 7, 6, 4, 3, 2, 2]
    );
    assert_eq!(loki_label_name("9.x-y"), "_9_x_y");
    assert_eq!(loki_label_name(""), "_");
    assert_eq!(gelf_field_name("id"), "_id_");
    assert_eq!(syslog_sd_name(""), "_");
    assert_eq!(syslog_timestamp(0), "1970-01-01T00:00:00.000000Z");
    assert_eq!(
        [
            json!(null),
            json!(true),
            json!(3),
            json!(1.0),
            json!(0.5),
            json!([1])
        ]
        .iter()
        .map(value_text)
        .collect::<Vec<_>>(),
        [
            None,
            Some("true".into()),
            Some("3".into()),
            Some("1".into()),
            Some("0.5".into()),
            Some("[1]".into())
        ]
    );
}
