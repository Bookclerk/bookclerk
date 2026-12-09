//! `/bucket/*` end to end: the HTTP routes, the vat-thread dispatcher and a
//! bucket-only grant over an in-memory destination.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::pin::Pin;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bookclerk_plugin_abi::{
    ByteRange, CopyResult, Destination, ListOptions, ListPage, ObjectInfo, ObjectMetadata,
    PluginError, PutResult, ReadResult, Result as AbiResult, WriteOptions,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::{dispatch_granted, handle_conn, GrantedSlot, GrantedTable};

/// One stored object: content type and bytes.
type StoredObject = (Option<String>, Vec<u8>);

/// A bucket kept in memory, keyed as the guest sees it.
#[derive(Default)]
struct MemoryBucket {
    /// Objects by key: content type and bytes.
    objects: RefCell<BTreeMap<String, StoredObject>>,
}

#[async_trait::async_trait(?Send)]
impl Destination for MemoryBucket {
    async fn head(&self, key: &str) -> AbiResult<Option<ObjectMetadata>> {
        Ok(self
            .objects
            .borrow()
            .get(key)
            .map(|(ct, bytes)| ObjectMetadata {
                key: key.to_string(),
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                content_type: ct.clone(),
                etag: Some("\"e1\"".into()),
                ..ObjectMetadata::default()
            }))
    }

    async fn list(&self, options: ListOptions) -> AbiResult<ListPage> {
        Ok(ListPage {
            objects: self
                .objects
                .borrow()
                .iter()
                .filter(|(key, _)| key.starts_with(&options.prefix))
                .map(|(key, (_, bytes))| ObjectInfo {
                    key: key.clone(),
                    size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    ..ObjectInfo::default()
                })
                .collect(),
            ..ListPage::default()
        })
    }

    async fn get(&self, key: &str, range: Option<ByteRange>) -> AbiResult<ReadResult> {
        let (ct, bytes) = self
            .objects
            .borrow()
            .get(key)
            .cloned()
            .ok_or_else(|| PluginError::not_found(key))?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let slice = match range {
            None => bytes,
            Some(range) => {
                let start = usize::try_from(range.offset)
                    .unwrap_or(usize::MAX)
                    .min(bytes.len());
                let end = range
                    .length
                    .map_or(bytes.len(), |len| {
                        start.saturating_add(usize::try_from(len).unwrap_or(usize::MAX))
                    })
                    .min(bytes.len());
                bytes[start..end].to_vec()
            }
        };
        Ok(ReadResult {
            meta: ObjectMetadata {
                key: key.to_string(),
                size,
                content_type: ct,
                etag: Some(if key.ends_with(".clean") {
                    "\"e1\"".into()
                } else {
                    "bad\r\nx-injected: 1".into()
                }),
                modified_at_ms: Some(1_700_000_000_000),
                ..ObjectMetadata::default()
            },
            body: Box::pin(std::io::Cursor::new(slice)),
        })
    }

    async fn put(
        &self,
        key: &str,
        mut body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> AbiResult<PutResult> {
        if key == "refused" {
            return Err(PluginError::payload_too_large("too big for this bucket"));
        }
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes)
            .await
            .map_err(|err| PluginError::internal(err.to_string()))?;
        let written = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.objects
            .borrow_mut()
            .insert(key.to_string(), (options.content_type, bytes));
        Ok(PutResult {
            key: key.to_string(),
            bytes_written: written,
            etag: Some("\"e1\"".into()),
            ..PutResult::default()
        })
    }

    async fn copy(&self, _from: &str, _to: &str) -> AbiResult<CopyResult> {
        Err(PluginError::unsupported("copy"))
    }

    async fn delete(&self, key: &str) -> AbiResult<()> {
        self.objects.borrow_mut().remove(key);
        Ok(())
    }
}

/// Sends one raw request through `handle_conn` and returns the whole reply.
async fn exchange(cmds: mpsc::Sender<super::GrantedCmd>, request: Vec<u8>) -> String {
    let (client, server) = tokio::io::duplex(1 << 16);
    let serve = tokio::task::spawn_local(async move { handle_conn(server, "bridge", cmds).await });
    let (mut reader, mut writer) = tokio::io::split(client);
    // The server may answer and hang up before reading a large body, so
    // the write runs beside the read and a broken pipe is not a failure.
    let write = tokio::task::spawn_local(async move {
        let _ = writer.write_all(&request).await;
        writer
    });
    let mut reply = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_to_end(&mut reply))
        .await
        .expect("reply in time")
        .expect("read reply");
    drop(write.await);
    let _ = serve.await;
    String::from_utf8_lossy(&reply).into_owned()
}

/// A JSON `POST /bucket/<op>` request with the given grant.
fn post(grant: &str, op: &str, body: &str) -> Vec<u8> {
    format!(
        "POST /bucket/{op} HTTP/1.1\r\nAuthorization: Bearer {grant}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// The body after the response head.
fn body(reply: &str) -> &str {
    reply.split_once("\r\n\r\n").map_or("", |(_, body)| body)
}

#[tokio::test(flavor = "current_thread")]
async fn bucket_routes_round_trip_through_the_grant() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let bucket = Rc::new(MemoryBucket::default());
            let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
            table.borrow_mut().insert(
                "g-bucket".into(),
                GrantedSlot::bucket_only(
                    Rc::clone(&bucket) as Rc<dyn Destination>,
                    Instant::now() + Duration::from_secs(60),
                ),
            );
            table.borrow_mut().insert(
                "g-kv".into(),
                GrantedSlot::bucket_only(
                    Rc::clone(&bucket) as Rc<dyn Destination>,
                    Instant::now() + Duration::from_secs(60),
                ),
            );
            table
                .borrow_mut()
                .get_mut("g-kv")
                .expect("slot")
                .bucket = None;
            let (cmds, rx) = mpsc::channel(8);
            tokio::task::spawn_local(dispatch_granted(rx, Rc::clone(&table)));

            let put = exchange(
                cmds.clone(),
                b"PUT /bucket/put?key=logs%2F2026%2Fa.parquet HTTP/1.1\r\nAuthorization: Bearer g-bucket\r\nContent-Type: application/vnd.apache.parquet\r\nContent-Length: 10\r\n\r\n0123456789".to_vec(),
            )
            .await;
            assert!(put.starts_with("HTTP/1.1 200"), "{put}");
            let put: serde_json::Value = serde_json::from_str(body(&put)).expect("json");
            assert_eq!(put["key"], "logs/2026/a.parquet");
            assert_eq!(put["bytesWritten"], 10);

            let get = exchange(
                cmds.clone(),
                b"GET /bucket/get?key=logs%2F2026%2Fa.parquet&offset=2&length=3 HTTP/1.1\r\nAuthorization: Bearer g-bucket\r\n\r\n".to_vec(),
            )
            .await;
            assert!(get.contains("x-bookclerk-size: 10\r\n"), "{get}");
            assert!(
                get.contains("x-bookclerk-content-type: application/vnd.apache.parquet\r\n"),
                "{get}"
            );
            assert!(!get.contains("x-injected"), "an etag with CRLF is never echoed: {get}");
            assert_eq!(body(&get), "3\r\n234\r\n0\r\n\r\n");

            let head = exchange(cmds.clone(), post("g-bucket", "head", r#"{"key":"logs/2026/a.parquet"}"#)).await;
            let head: serde_json::Value = serde_json::from_str(body(&head)).expect("json");
            assert_eq!(head["object"]["size"], 10);
            let missing = exchange(cmds.clone(), post("g-bucket", "head", r#"{"key":"nope"}"#)).await;
            assert_eq!(body(&missing), r#"{"object":null}"#);

            let list = exchange(cmds.clone(), post("g-bucket", "list", r#"{"prefix":"logs/"}"#)).await;
            let list: serde_json::Value = serde_json::from_str(body(&list)).expect("json");
            assert_eq!(list["objects"][0]["key"], "logs/2026/a.parquet");

            let escape = exchange(cmds.clone(), post("g-bucket", "head", r#"{"key":"../other"}"#)).await;
            assert!(escape.starts_with("HTTP/1.1 400"), "{escape}");
            assert!(escape.contains("invalid_params"), "{escape}");
            let escape_get = exchange(
                cmds.clone(),
                b"GET /bucket/get?key=..%2Fx HTTP/1.1\r\nAuthorization: Bearer g-bucket\r\n\r\n".to_vec(),
            )
            .await;
            assert!(escape_get.starts_with("HTTP/1.1 400"), "{escape_get}");

            let other_grant = exchange(cmds.clone(), post("g-kv", "head", r#"{"key":"a"}"#)).await;
            assert!(other_grant.starts_with("HTTP/1.1 403"), "{other_grant}");
            assert!(other_grant.contains("bucket not granted"), "{other_grant}");
            let unknown = exchange(cmds.clone(), post("g-bucket", "copy", r#"{"key":"a"}"#)).await;
            assert!(unknown.starts_with("HTTP/1.1 404"), "{unknown}");

            let deleted = exchange(cmds.clone(), post("g-bucket", "delete", r#"{"key":"logs/2026/a.parquet"}"#)).await;
            assert_eq!(body(&deleted), "{}");
            assert!(bucket.objects.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn bucket_routes_answer_every_refusal_on_the_connection() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let bucket = Rc::new(MemoryBucket::default());
            bucket
                .objects
                .borrow_mut()
                .insert("a.clean".into(), (None, b"abc".to_vec()));
            let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
            for (grant, expires) in [
                ("g-live", Instant::now() + Duration::from_secs(60)),
                ("g-expired", Instant::now()),
            ] {
                table.borrow_mut().insert(
                    grant.into(),
                    GrantedSlot::bucket_only(Rc::clone(&bucket) as Rc<dyn Destination>, expires),
                );
            }
            let (cmds, rx) = mpsc::channel(8);
            tokio::task::spawn_local(dispatch_granted(rx, Rc::clone(&table)));
            let get = |grant: &str, query: &str| {
                format!("GET /bucket/get?{query} HTTP/1.1\r\nAuthorization: Bearer {grant}\r\n\r\n")
                    .into_bytes()
            };

            let clean = exchange(cmds.clone(), get("g-live", "key=a.clean")).await;
            assert!(clean.contains("x-bookclerk-etag: \"e1\"\r\n"), "{clean}");
            assert!(clean.contains("x-bookclerk-modified-at-ms: 1700000000000\r\n"), "{clean}");

            let missing = exchange(cmds.clone(), get("g-live", "key=nope")).await;
            assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
            let unknown = exchange(cmds.clone(), get("g-gone", "key=a.clean")).await;
            assert!(unknown.starts_with("HTTP/1.1 403"), "{unknown}");
            let expired = exchange(cmds.clone(), get("g-expired", "key=a.clean")).await;
            assert!(expired.contains("grant expired"), "{expired}");
            assert!(!table.borrow().contains_key("g-expired"), "an expired grant is dropped");

            let too_large = exchange(
                cmds.clone(),
                b"POST /bucket/head HTTP/1.1\r\nAuthorization: Bearer g-live\r\nContent-Length: 999999\r\n\r\n"
                    .to_vec(),
            )
            .await;
            assert!(too_large.starts_with("HTTP/1.1 413"), "{too_large}");
            let unframed = exchange(
                cmds.clone(),
                b"POST /bucket/head HTTP/1.1\r\nAuthorization: Bearer g-live\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n"
                    .to_vec(),
            )
            .await;
            assert!(unframed.starts_with("HTTP/1.1 400"), "{unframed}");

            let put = |query: &str, extra: &str, body: &str| {
                format!(
                    "PUT /bucket/put?{query} HTTP/1.1\r\nAuthorization: Bearer g-live\r\n{extra}\r\n{body}"
                )
                .into_bytes()
            };
            let bad_key = exchange(cmds.clone(), put("key=..%2Fx", "Content-Length: 1\r\n", "x")).await;
            assert!(bad_key.starts_with("HTTP/1.1 400"), "{bad_key}");
            let ambiguous = exchange(
                cmds.clone(),
                put("key=b", "Content-Length: 1\r\nTransfer-Encoding: chunked\r\n", "x"),
            )
            .await;
            assert!(ambiguous.contains("malformed body"), "{ambiguous}");
            let refused = exchange(cmds.clone(), put("key=refused", "Content-Length: 1\r\n", "x")).await;
            assert!(refused.starts_with("HTTP/1.1 413"), "{refused}");
            assert!(refused.contains("payload_too_large"), "{refused}");
            let large = "x".repeat(1 << 20);
            let refused_large = exchange(
                cmds.clone(),
                put("key=refused", &format!("Content-Length: {}\r\n", large.len()), &large),
            )
            .await;
            assert!(refused_large.starts_with("HTTP/1.1 413"), "{refused_large}");
            assert!(refused_large.contains("payload_too_large"), "{refused_large}");
            // A body that stalls: the refusal still comes back at once.
            let stalled =
                exchange(cmds.clone(), put("key=refused", "Content-Length: 100\r\n", "x")).await;
            assert!(stalled.starts_with("HTTP/1.1 413"), "{stalled}");
            let broken = exchange(
                cmds.clone(),
                put("key=broken", "Transfer-Encoding: chunked\r\n", "zz\r\nnot hex\r\n0\r\n\r\n"),
            )
            .await;
            assert!(broken.starts_with("HTTP/1.1 400"), "{broken}");
            assert!(!bucket.objects.borrow().contains_key("broken"), "a broken body is not stored");
            let wrong = exchange(cmds.clone(), get("g-live", "key=a.clean").into_iter().map(|b| if b == b'G' { b'D' } else { b }).collect()).await;
            assert!(wrong.starts_with("HTTP/1.1 404"), "{wrong}");
        })
        .await;
}
