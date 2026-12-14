//! `/metrics/write` end to end: the HTTP route, the vat-thread dispatcher
//! and a metrics-only grant over a recording dataset.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bookclerk_plugin_abi::{
    DataPoint, DataPointValue, DataPointsWritten, MetricsDataset, PluginError, Result as AbiResult,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::{dispatch_granted, handle_conn, GrantedSlot, GrantedTable};

/// A dataset that keeps every point it is handed.
#[derive(Default)]
struct RecordingDataset {
    /// Points written, in order.
    points: RefCell<Vec<DataPoint>>,
}

#[async_trait::async_trait(?Send)]
impl MetricsDataset for RecordingDataset {
    async fn write_data_points(&self, points: Vec<DataPoint>) -> AbiResult<DataPointsWritten> {
        if points
            .iter()
            .any(|point| point.doubles.first() == Some(&-1.0))
        {
            return Err(PluginError::payload_too_large("too many points"));
        }
        let accepted = u32::try_from(points.len()).unwrap_or(u32::MAX);
        self.points.borrow_mut().extend(points);
        Ok(DataPointsWritten { accepted })
    }
}

/// Sends one raw request through `handle_conn` and returns the whole reply.
async fn exchange(cmds: mpsc::Sender<super::GrantedCmd>, request: Vec<u8>) -> String {
    let (client, server) = tokio::io::duplex(1 << 16);
    let serve = tokio::task::spawn_local(async move { handle_conn(server, "bridge", cmds).await });
    let (mut reader, mut writer) = tokio::io::split(client);
    // The server may answer and hang up before reading the body.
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

/// A `POST /metrics/write` request with the given grant and body.
fn write(grant: &str, body: &str) -> Vec<u8> {
    format!(
        "POST /metrics/write HTTP/1.1\r\nAuthorization: Bearer {grant}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[tokio::test(flavor = "current_thread")]
async fn metrics_write_reaches_the_granted_dataset_and_refuses_the_rest() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let dataset = Rc::new(RecordingDataset::default());
            let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
            let live = Instant::now() + Duration::from_secs(60);
            table.borrow_mut().insert(
                "g-metrics".into(),
                GrantedSlot::metrics_only(Rc::clone(&dataset) as Rc<dyn MetricsDataset>, live),
            );
            table.borrow_mut().insert(
                "g-expired".into(),
                GrantedSlot::metrics_only(
                    Rc::clone(&dataset) as Rc<dyn MetricsDataset>,
                    Instant::now(),
                ),
            );
            let mut other = GrantedSlot::metrics_only(
                Rc::clone(&dataset) as Rc<dyn MetricsDataset>,
                live,
            );
            other.metrics_dataset = None;
            table.borrow_mut().insert("g-other".into(), other);
            let (cmds, rx) = mpsc::channel(8);
            tokio::task::spawn_local(dispatch_granted(rx, Rc::clone(&table)));

            let ok = exchange(
                cmds.clone(),
                write(
                    "g-metrics",
                    r#"{"points":[{"blobs":["libro",null,{"b64":"q80="}],"doubles":[1.5],"indexes":["acct"]}]}"#,
                ),
            )
            .await;
            assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
            assert!(ok.ends_with(r#"{"accepted":1}"#), "{ok}");
            let points = dataset.points.borrow().clone();
            assert_eq!(points.len(), 1);
            assert_eq!(
                points[0].blobs,
                vec![
                    DataPointValue::Text("libro".into()),
                    DataPointValue::Null,
                    DataPointValue::Bytes(vec![0xab, 0xcd]),
                ]
            );

            let refused = exchange(
                cmds.clone(),
                write("g-metrics", r#"{"points":[{"doubles":[-1.0]}]}"#),
            )
            .await;
            assert!(refused.contains("payload_too_large"), "{refused}");

            let malformed = exchange(cmds.clone(), write("g-metrics", r#"{"points":[{"x":1}]}"#)).await;
            assert!(malformed.starts_with("HTTP/1.1 400"), "{malformed}");

            let unknown = exchange(cmds.clone(), write("g-gone", r#"{"points":[]}"#)).await;
            assert!(unknown.starts_with("HTTP/1.1 403"), "{unknown}");
            let expired = exchange(cmds.clone(), write("g-expired", r#"{"points":[]}"#)).await;
            assert!(expired.contains("grant expired"), "{expired}");
            assert!(!table.borrow().contains_key("g-expired"), "an expired grant is dropped");
            let not_granted = exchange(cmds.clone(), write("g-other", r#"{"points":[]}"#)).await;
            assert!(not_granted.contains("metrics dataset not granted"), "{not_granted}");

            let too_large = exchange(
                cmds.clone(),
                b"POST /metrics/write HTTP/1.1\r\nAuthorization: Bearer g-metrics\r\nContent-Length: 99999999\r\n\r\n"
                    .to_vec(),
            )
            .await;
            assert!(too_large.starts_with("HTTP/1.1 413"), "{too_large}");
            let unframed = exchange(
                cmds.clone(),
                b"POST /metrics/write HTTP/1.1\r\nAuthorization: Bearer g-metrics\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n"
                    .to_vec(),
            )
            .await;
            assert!(unframed.starts_with("HTTP/1.1 400"), "{unframed}");
            assert_eq!(dataset.points.borrow().len(), 1, "refused writes write nothing");
        })
        .await;
}
