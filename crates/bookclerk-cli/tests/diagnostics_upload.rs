//! `bookclerk diagnostics upload` reports what the collector answered.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Output;

use common::{bookclerk_command, stderr};

/// The report ID the stand-in collector gives.
const REPORT_ID: &str = "0e9ced79-df3c-4dae-872b-2e5772b06e69";

/// Runs `bookclerk diagnostics upload` against a collector that gives
/// `status` and `body` to every report.
///
/// # Returns
///
/// The command's output, and how many reports the collector got.
fn upload(status: &str, body: &str) -> (Output, usize) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // Counts reports until a request for `/stop`.
    let collector = bookclerk_config::task::thread(move || {
        let mut reports = 0;
        loop {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            if request.contains("/stop") {
                return reports;
            }
            reports += 1;
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim().to_ascii_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            reader.get_mut().write_all(reply.as_bytes()).unwrap();
        }
    });

    let files = tempfile::tempdir().unwrap();
    write_diagnostics_config(files.path(), &format!("http://{addr}"));
    let output = bookclerk_command(files.path())
        .args(["diagnostics", "upload"])
        .output()
        .expect("spawn bookclerk");
    std::net::TcpStream::connect(addr)
        .unwrap()
        .write_all(b"GET /stop HTTP/1.1\r\n\r\n")
        .unwrap();
    (output, collector.join().unwrap())
}

/// Writes a configuration that shares reports with `collector`.
fn write_diagnostics_config(files: &Path, collector: &str) {
    fs::write(
        files.join("config.toml"),
        format!("[diagnostics]\nshare_reports = true\ncollector_url = \"{collector}\"\n"),
    )
    .unwrap();
}

#[test]
fn an_accepted_report_is_named() {
    let body = format!(r#"{{"ok":true,"report_id":"{REPORT_ID}","received_at_unix_ms":1}}"#);
    let (output, reports) = upload("201 Created", &body);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(text.contains(&format!("report_id={REPORT_ID}")), "{text}");
    assert_eq!(reports, 1);
}

#[test]
fn a_refused_report_fails_the_command_and_is_not_followed_by_another() {
    for (status, reason) in [
        ("429 Too Many Requests", "takes no more reports for now"),
        ("503 Service Unavailable", "503"),
    ] {
        let (output, reports) = upload(status, "");
        assert!(!output.status.success(), "{status}");
        let text = stderr(&output);
        assert!(text.contains("the report was not sent"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert_eq!(reports, 1, "{status}");
    }
}
