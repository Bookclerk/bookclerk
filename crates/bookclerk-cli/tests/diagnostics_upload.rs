//! `bookclerk diagnostics upload` says whether the collector took the report.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::process::{Command, Output};

/// Runs the command against a collector that gives `status` and `body` to
/// every request. Returns what the command printed and the requests it sent.
fn upload(status: &str, body: &str) -> (Output, Vec<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // Ends with the test process; it passes on each request it read.
    let (seen, requests) = std::sync::mpsc::channel();
    let _collector = bookclerk_config::task::thread(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let read = stream.read(&mut chunk).unwrap();
                request.extend_from_slice(&chunk[..read]);
                if read == 0 || is_complete(&request) {
                    break;
                }
            }
            // A connection that sends nothing is no report.
            if request.is_empty() {
                continue;
            }
            // Passed on before the answer lets the command end.
            let request = String::from_utf8_lossy(&request).into_owned();
            if seen.send(request).is_err() {
                break;
            }
            stream.write_all(answer.as_bytes()).unwrap();
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[diagnostics]\nshare_reports = true\ncollector_url = \"{url}\"\n\
             upload_on_error_burst = true\nerror_burst_threshold = 1\n"
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_bookclerk"))
        .env("BOOKCLERK_FILES_DIR", dir.path())
        .env("BOOKCLERK_CONFIG", &config)
        // A missing media worker is an error of its own, which would send a
        // report too. Any file stands in for it: this command never runs it.
        .env("BOOKCLERK_MEDIA_WORKER", env!("CARGO_BIN_EXE_bookclerk"))
        .args(["--format", "json", "diagnostics", "upload"])
        .output()
        .unwrap();
    (output, requests.try_iter().collect())
}

/// Whether `request` holds its headers and the whole body they announce.
fn is_complete(request: &[u8]) -> bool {
    let Some(end) = request.windows(4).position(|four| four == b"\r\n\r\n") else {
        return false;
    };
    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
    let length: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map_or(0, |length| length.trim().parse().unwrap());
    request.len() >= end + 4 + length
}

#[test]
fn an_accepted_report_prints_its_id() {
    let id = "0e9ced79-df3c-4dae-872b-2e5772b06e69";
    let (output, reports) = upload(
        "201 Created",
        &format!(r#"{{"ok":true,"report_id":"{id}","received_at_unix_ms":1}}"#),
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(reports.len(), 1, "{reports:#?}\n{output:?}");
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["uploaded"], true);
    assert_eq!(printed["report_id"], id);
}

#[test]
fn a_refused_report_fails_the_command() {
    let (output, reports) = upload("429 Too Many Requests", "{}");
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("refused the report (HTTP 429)"), "{error}");
    // The failure itself is not sent as another report.
    assert_eq!(reports.len(), 1, "{reports:#?}\n{output:?}");
}
