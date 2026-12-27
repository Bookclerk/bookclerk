//! Throwaway prototype: does a book keep playing on a locked phone when its
//! audio arrives over a WebRTC data channel?
//!
//! Serves a test page, answers WebRTC offers, and sends byte ranges of the
//! books in one folder. It is not the design of `bookclerk-direct`, and it is
//! never merged. See `README.md`.

mod rtc;

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

/// Longest range one request may ask for.
pub const MAX_RANGE: u64 = 4 * 1024 * 1024;

/// One file that can be played.
#[derive(Clone)]
pub struct Book {
    /// Where the file is.
    path: PathBuf,
    /// Its length in bytes.
    pub size: u64,
    /// Its media type.
    mime: &'static str,
}

impl Book {
    /// Reads bytes `start..=end`, at most [`MAX_RANGE`] of them.
    pub fn read(&self, start: u64, end: u64) -> Result<Vec<u8>> {
        anyhow::ensure!(start <= end && end < self.size, "range outside the file");
        let len = end - start + 1;
        anyhow::ensure!(len <= MAX_RANGE, "range too long");
        let mut file = std::fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(start))?;
        let mut out = vec![0; usize::try_from(len)?];
        file.read_exact(&mut out)?;
        Ok(out)
    }
}

/// What every handler shares.
pub struct App {
    /// Books by the id used in addresses.
    pub books: BTreeMap<String, Book>,
    /// The results file, one JSON object on each line.
    log: Mutex<std::fs::File>,
    /// `STUN` server the host asks for its outside address, if any.
    pub stun: Option<String>,
    /// A UDP port the home router forwards here. One connection at a time.
    pub port: Option<u16>,
    /// The connection that holds `port`.
    pub holder: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// ICE servers handed to the page.
    ice: Value,
}

impl App {
    /// Appends one line to the results.
    pub fn log(&self, source: &str, value: Value) {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or_default();
        let line = json!({ "at": at as u64, "source": source, "event": value });
        println!("{line}");
        if let Ok(mut file) = self.log.lock() {
            let _ = writeln!(file, "{line}");
        }
    }
}

/// Lists the playable files in `dir`.
fn books(dir: &str) -> Result<BTreeMap<String, Book>> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read {dir}"))? {
        let path = entry?.path();
        let mime = match path.extension().and_then(|e| e.to_str()) {
            Some("mp3") => "audio/mpeg",
            Some("m4b" | "m4a") => "audio/mp4",
            _ => continue,
        };
        let size = std::fs::metadata(&path)?.len();
        let ext = path.extension().unwrap_or_default().to_string_lossy();
        // The id says nothing about the title, so logs do not either.
        out.insert(format!("{}.{ext}", out.len()), Book { path, size, mime });
    }
    anyhow::ensure!(!out.is_empty(), "no .mp3, .m4a or .m4b files in {dir}");
    Ok(out)
}

/// An unguessable path segment, so only people with the link reach the test.
fn secret() -> Result<String> {
    let mut raw = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// A static file with the headers the page needs.
fn asset(mime: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

/// What the page needs before it starts.
async fn config(State(app): State<Arc<App>>) -> Json<Value> {
    let books: Vec<Value> = app
        .books
        .iter()
        .map(|(id, b)| json!({ "id": id, "size": b.size, "mime": b.mime }))
        .collect();
    Json(json!({ "books": books, "iceServers": app.ice }))
}

/// Answers one WebRTC offer.
async fn offer(State(app): State<Arc<App>>, body: Bytes) -> Response {
    match rtc::accept(app.clone(), &body).await {
        Ok(answer) => ([(header::CONTENT_TYPE, "application/json")], answer).into_response(),
        Err(e) => {
            app.log("host", json!({ "offer_failed": e.to_string() }));
            StatusCode::BAD_REQUEST.into_response()
        }
    }
}

/// Keeps one result line sent by the page or its service worker.
async fn log(State(app): State<Arc<App>>, body: Bytes) -> StatusCode {
    match serde_json::from_slice(&body) {
        Ok(value) => {
            app.log("phone", value);
            StatusCode::NO_CONTENT
        }
        Err(_) => StatusCode::BAD_REQUEST,
    }
}

/// Serves a book over plain HTTP, for comparison.
async fn plain(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(book) = app.books.get(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok())));
    let (start, end) = range.unwrap_or((0, None));
    let end = end
        .unwrap_or(book.size - 1)
        .min(book.size - 1)
        .min(start.saturating_add(MAX_RANGE - 1));
    app.log("host", json!({ "plain_range": [start, end] }));
    let Ok(body) = book.read(start, end) else {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    };
    let mut res = (StatusCode::PARTIAL_CONTENT, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(book.mime));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{}", book.size)) {
        h.insert(header::CONTENT_RANGE, v);
    }
    res
}

#[tokio::main]
async fn main() -> Result<()> {
    str0m::crypto::from_feature_flags().install_process_default();
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let listen: SocketAddr = var("LISTEN").unwrap_or("127.0.0.1:8790".into()).parse()?;
    let stun = match var("STUN").as_deref() {
        Some("off") => None,
        other => Some(other.unwrap_or("stun.cloudflare.com:3478").to_owned()),
    };
    let mut ice = vec![];
    if let Some(s) = &stun {
        ice.push(json!({ "urls": format!("stun:{s}") }));
    }
    if let (Some(urls), Some(username), Some(credential)) = (
        var("TURN_URLS"),
        var("TURN_USERNAME"),
        var("TURN_CREDENTIAL"),
    ) {
        let urls: Vec<&str> = urls.split(',').collect();
        ice.push(json!({ "urls": urls, "username": username, "credential": credential }));
    }
    let results = var("RESULTS").unwrap_or("results.jsonl".into());
    let app = Arc::new(App {
        books: books(&var("BOOKS").unwrap_or("books".into()))?,
        log: Mutex::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&results)?,
        ),
        stun,
        port: var("UDP_PORT").map(|p| p.parse()).transpose()?,
        holder: tokio::sync::Mutex::new(None),
        ice: json!(ice),
    });

    let key = match var("LINK_KEY") {
        Some(k) => k,
        None => secret()?,
    };
    let pages = Router::new()
        .route(
            "/",
            get(|| async {
                asset(
                    "text/html; charset=utf-8",
                    include_str!("../web/index.html"),
                )
            }),
        )
        .route(
            "/page.js",
            get(|| async { asset("text/javascript", include_str!("../web/page.js")) }),
        )
        .route(
            "/sw.js",
            get(|| async { asset("text/javascript", include_str!("../web/sw.js")) }),
        )
        .route("/config", get(config))
        .route("/offer", post(offer))
        .route("/log", post(log))
        .route("/plain/{id}", get(plain))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(app);
    // The trailing slash matters: it is the service worker's scope.
    let router = Router::new().nest(&format!("/{key}/"), pages);
    let listener = tokio::net::TcpListener::bind(listen).await?;
    println!("Open http://{listen}/{key}/ (results in {results})");
    axum::serve(listener, router).await?;
    Ok(())
}
