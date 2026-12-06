//! Minimal HTTP/1.1 client for the workerd bridge (JSON control plane, Cap'n
//! Proto `/invoke` bodies, and streamed object bodies).

#![allow(clippy::missing_docs_in_private_items)]

use std::pin::Pin;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::bridge_addr::{BridgeAddr, BridgeStream};

use bookclerk_plugin_abi::{ObjectMetadata, PutResult, MAX_SCALAR_BYTES};

/// Generate a 32-byte hex bearer token for one isolate (`BRIDGE_TOKEN`).
#[must_use]
pub fn generate_bridge_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// `GET /health` on the bridge at `addr` with `token`, through
/// [`BridgeHttp::health`].
///
/// The launcher polls this until the isolate is up. Like every other bridge
/// request it never consults proxy environment variables, so the session
/// token stays on loopback.
///
/// # Arguments
///
/// * `addr` - Where the bridge listens (Unix socket, or loopback TCP on
///   Windows).
/// * `token` - The session's `BRIDGE_TOKEN`.
///
/// # Errors
///
/// The errors of [`BridgeHttp::health`].
pub async fn check_health(addr: &BridgeAddr, token: &str) -> Result<()> {
    BridgeHttp {
        addr: addr.clone(),
        token: token.to_owned(),
    }
    .health()
    .await
}

/// Loopback HTTP client for the isolate bridge.
///
/// It writes HTTP/1.1 straight to the bridge socket (a Unix socket in the
/// session directory, or `127.0.0.1` on Windows), so proxy environment
/// variables (`ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY`) never route a
/// request, and the bearer token never leaves the jail.
#[derive(Clone)]
pub struct BridgeHttp {
    /// Where the bridge listens.
    pub addr: BridgeAddr,
    /// Bearer token (`BRIDGE_TOKEN`).
    pub token: String,
}

impl BridgeHttp {
    /// `GET /health`: whether the bridge is up and accepts this token.
    ///
    /// # Errors
    ///
    /// Returns transport failures, `bridge unauthorized` on 401, and any other
    /// non-2xx status as `bridge HTTP <status>`.
    pub async fn health(&self) -> Result<()> {
        let (status, headers, rest, mut stream) =
            self.exchange("GET", "/health", &[], None).await?;
        if status == 401 {
            bail!("bridge unauthorized");
        }
        if !(200..300).contains(&status) {
            let body = read_body(&mut stream, &headers, rest).await?;
            bail!("bridge HTTP {status}: {}", String::from_utf8_lossy(&body));
        }
        Ok(())
    }

    /// POST JSON and parse a JSON object response.
    ///
    /// # Errors
    ///
    /// Returns transport, HTTP, or JSON failures, including bridge `{error}`.
    pub async fn json_post(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let payload = serde_json::to_vec(body)?;
        if payload.len() > MAX_SCALAR_BYTES as usize {
            anyhow::bail!("payload_too_large: JSON body of {} bytes", payload.len());
        }
        let (status, headers, rest, mut stream) = self
            .exchange(
                "POST",
                path,
                &[("content-type", "application/json")],
                Some(&payload),
            )
            .await?;
        let body = read_body(&mut stream, &headers, rest).await?;
        if status == 401 {
            bail!("bridge unauthorized");
        }
        let value: serde_json::Value =
            serde_json::from_slice(&body).context("parse bridge JSON")?;
        if let Some(err) = value.get("error") {
            let code = err
                .get("code")
                .and_then(|c| c.as_str())
                .unwrap_or("internal");
            let message = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("bridge error");
            bail!("{code}: {message}");
        }
        if !(200..300).contains(&status) {
            bail!("bridge HTTP {status}: {}", String::from_utf8_lossy(&body));
        }
        Ok(value)
    }

    /// GET a streamed object body plus metadata headers.
    ///
    /// # Errors
    ///
    /// Returns transport or HTTP failures.
    pub async fn get_stream(
        &self,
        path: &str,
    ) -> Result<(ObjectMetadata, Pin<Box<dyn AsyncRead + Send>>)> {
        self.get_stream_headers(path, &[]).await
    }

    /// GET a streamed object body plus metadata headers, with extra request headers.
    ///
    /// # Errors
    ///
    /// Returns transport or HTTP failures. A non-2xx reply that carries the
    /// isolate's `{ error: { code, message, details? } }` envelope fails
    /// with that [`bookclerk_plugin_abi::PluginError`] (downcast it to keep
    /// its code and details), any other as `bridge HTTP <status>`.
    pub async fn get_stream_headers(
        &self,
        path: &str,
        extra: &[(&str, &str)],
    ) -> Result<(ObjectMetadata, Pin<Box<dyn AsyncRead + Send>>)> {
        let (status, headers, rest, stream) = self.exchange("GET", path, extra, None).await?;
        if status == 401 {
            bail!("bridge unauthorized");
        }
        if !(200..300).contains(&status) {
            let mut stream = stream;
            let body = read_body(&mut stream, &headers, rest).await?;
            if let Some(err) = envelope_error(&body) {
                return Err(anyhow::Error::new(err));
            }
            bail!("bridge HTTP {status}: {}", String::from_utf8_lossy(&body));
        }
        let meta = ObjectMetadata {
            key: header(&headers, "x-bookclerk-key").unwrap_or_default(),
            size: header(&headers, "x-bookclerk-size")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            content_type: header(&headers, "x-bookclerk-content-type"),
            etag: header(&headers, "x-bookclerk-etag"),
            sha256: None,
            ..Default::default()
        };
        let body = body_reader(stream, headers, rest);
        Ok((meta, body))
    }

    /// Asks the bridge what a fetched file's body failed with after it sent
    /// bytes (`GET /fetch/stream/failure?id=`).
    ///
    /// # Arguments
    ///
    /// * `path` - Request path with its query.
    ///
    /// # Returns
    ///
    /// The isolate's recorded error (see [`stream_failure_reply`]), or
    /// `None` when it recorded none or the bridge could not be asked.
    pub async fn get_stream_failure(
        &self,
        path: &str,
    ) -> Option<bookclerk_plugin_abi::PluginError> {
        let (status, headers, rest, mut stream) =
            self.exchange("GET", path, &[], None).await.ok()?;
        let body = read_body(&mut stream, &headers, rest).await.ok()?;
        stream_failure_reply(status, &body)
    }

    /// `DELETE` a path, reading and discarding the reply.
    ///
    /// # Arguments
    ///
    /// * `path` - Request path with its query.
    ///
    /// # Errors
    ///
    /// Returns transport failures, `bridge unauthorized` on 401, and any other
    /// non-2xx status as `bridge HTTP <status>`.
    pub async fn delete(&self, path: &str) -> Result<()> {
        let (status, headers, rest, mut stream) = self.exchange("DELETE", path, &[], None).await?;
        let body = read_body(&mut stream, &headers, rest).await?;
        if status == 401 {
            bail!("bridge unauthorized");
        }
        if !(200..300).contains(&status) {
            bail!("bridge HTTP {status}: {}", String::from_utf8_lossy(&body));
        }
        Ok(())
    }

    /// PUT a streamed body.
    ///
    /// # Errors
    ///
    /// Returns transport, HTTP, or JSON failures.
    pub async fn put_stream(
        &self,
        path: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        content_type: Option<&str>,
        content_length: Option<u64>,
    ) -> Result<PutResult> {
        self.put_stream_headers(path, body, content_type, content_length, &[])
            .await
    }

    /// PUT a streamed body with extra request headers.
    ///
    /// # Errors
    ///
    /// Returns transport, HTTP, or JSON failures.
    pub async fn put_stream_headers(
        &self,
        path: &str,
        mut body: Pin<Box<dyn AsyncRead + Send>>,
        content_type: Option<&str>,
        content_length: Option<u64>,
        extra: &[(&str, &str)],
    ) -> Result<PutResult> {
        let mut stream = self.addr.connect().await?;
        let mut req = format!(
            "PUT {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nconnection: close\r\n",
            self.addr.host_header(),
            self.token
        );
        for (k, v) in extra {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if let Some(ct) = content_type {
            req.push_str(&format!("content-type: {ct}\r\n"));
        }
        if let Some(len) = content_length {
            req.push_str(&format!("content-length: {len}\r\n\r\n"));
            stream.write_all(req.as_bytes()).await?;
            let mut remaining = len;
            let mut buf = vec![0u8; 64 * 1024];
            while remaining > 0 {
                let want = remaining.min(buf.len() as u64) as usize;
                let n = body.read(&mut buf[..want]).await?;
                if n == 0 {
                    anyhow::bail!("unexpected eof before Content-Length {len}");
                }
                stream.write_all(&buf[..n]).await?;
                remaining -= n as u64;
            }
            let extra = body.read(&mut buf[..1]).await.unwrap_or(0);
            if extra > 0 {
                anyhow::bail!("payload_too_large: body exceeded Content-Length {len}");
            }
        } else {
            req.push_str("transfer-encoding: chunked\r\n\r\n");
            stream.write_all(req.as_bytes()).await?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = body.read(&mut buf).await?;
                if n == 0 {
                    stream.write_all(b"0\r\n\r\n").await?;
                    break;
                }
                let header = format!("{n:x}\r\n");
                stream.write_all(header.as_bytes()).await?;
                stream.write_all(&buf[..n]).await?;
                stream.write_all(b"\r\n").await?;
            }
        }
        stream.flush().await?;
        let (status, headers, rest) = read_response_head(&mut stream).await?;
        let raw = read_body(&mut stream, &headers, rest).await?;
        if !(200..300).contains(&status) {
            bail!("bridge HTTP {status}: {}", String::from_utf8_lossy(&raw));
        }
        let value: serde_json::Value =
            serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        if let Some(err) = value.get("error") {
            let code = err
                .get("code")
                .and_then(|c| c.as_str())
                .unwrap_or("internal");
            let message = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("bridge error");
            bail!("{code}: {message}");
        }
        Ok(PutResult {
            key: value
                .get("key")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            bytes_written: value
                .get("bytesWritten")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            etag: value
                .get("etag")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            sha256: None,
            ..Default::default()
        })
    }

    /// POST an unpacked Cap'n Proto message and read the whole reply.
    ///
    /// Unlike [`json_post`](Self::json_post) this does not interpret the
    /// status or the body: `/invoke` replies are Cap'n bytes on `200` and a
    /// JSON error envelope otherwise, and the caller owns that mapping.
    ///
    /// # Errors
    ///
    /// Returns transport failures, or `payload_too_large` when either body
    /// exceeds `max_body_bytes`.
    pub async fn capnp_post(
        &self,
        path: &str,
        extra: &[(&str, &str)],
        body: &[u8],
        max_body_bytes: u32,
    ) -> Result<CapnpResponse> {
        if body.len() > max_body_bytes as usize {
            bail!(
                "payload_too_large: Cap'n body of {} bytes exceeds {max_body_bytes}",
                body.len()
            );
        }
        let mut headers = Vec::with_capacity(extra.len() + 1);
        headers.push(("content-type", "application/x-capnp"));
        headers.extend_from_slice(extra);
        let (status, response_headers, rest, mut stream) =
            self.exchange("POST", path, &headers, Some(body)).await?;
        let body = read_body_capped(&mut stream, &response_headers, rest, max_body_bytes).await?;
        Ok(CapnpResponse {
            status,
            headers: response_headers,
            body,
        })
    }

    async fn exchange(
        &self,
        method: &str,
        path: &str,
        extra: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<(String, String)>, Vec<u8>, BridgeStream)> {
        let mut stream = self.addr.connect().await?;
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nconnection: close\r\n",
            self.addr.host_header(),
            self.token
        );
        for (k, v) in extra {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if let Some(body) = body {
            req.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
            stream.write_all(req.as_bytes()).await?;
            stream.write_all(body).await?;
        } else {
            req.push_str("\r\n");
            stream.write_all(req.as_bytes()).await?;
        }
        stream.flush().await?;
        let (status, headers, rest) = read_response_head(&mut stream).await?;
        Ok((status, headers, rest, stream))
    }
}

/// Fully buffered reply of [`BridgeHttp::capnp_post`].
pub struct CapnpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers as received (names keep the bridge's casing).
    pub headers: Vec<(String, String)>,
    /// Whole response body.
    pub body: Vec<u8>,
}

impl CapnpResponse {
    /// First non-empty header value with the given name (case-insensitive).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<String> {
        header(&self.headers, name)
    }
}

/// The isolate's error from a bridge error envelope
/// (`{ "error": { "code", "message", "details"? } }`), or `None` when the
/// body is not one.
///
/// # Arguments
///
/// * `body` - The reply body (guest-produced, untrusted; the
///   `bridge_error` fuzz target covers it).
#[must_use]
pub fn envelope_error(body: &[u8]) -> Option<bookclerk_plugin_abi::PluginError> {
    // Read as a value first, so only the object form counts (a struct also
    // deserializes from a JSON array) and a repeated key keeps its last value.
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let error = value.as_object()?.get("error")?;
    if !error.is_object() {
        return None;
    }
    serde_json::from_value(error.clone()).ok()
}

/// The error a reply to `GET /fetch/stream/failure` names: the isolate's
/// [`envelope_error`] when the reply is a failure status, `None` for a
/// success (no failure recorded), a `401` or any body that is not an
/// envelope.
///
/// # Arguments
///
/// * `status` - The reply's HTTP status.
/// * `body` - The reply body (guest-produced, untrusted; the
///   `bridge_error` fuzz target covers it).
#[must_use]
pub fn stream_failure_reply(status: u16, body: &[u8]) -> Option<bookclerk_plugin_abi::PluginError> {
    if (200..300).contains(&status) || status == 401 || status < 100 {
        return None;
    }
    envelope_error(body)
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
        .filter(|s| !s.is_empty())
}

async fn read_response_head(
    stream: &mut BridgeStream,
) -> Result<(u16, Vec<(String, String)>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(idx) = find_header_end(&buf) {
            let head = std::str::from_utf8(&buf[..idx]).context("response headers utf-8")?;
            let mut lines = head.split("\r\n");
            let status_line = lines.next().unwrap_or("");
            let status = status_line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| anyhow!("bad status line: {status_line}"))?;
            let mut headers = Vec::new();
            for line in lines {
                if line.is_empty() {
                    continue;
                }
                if let Some((k, v)) = line.split_once(':') {
                    headers.push((k.trim().to_string(), v.trim().to_string()));
                }
            }
            return Ok((status, headers, buf[idx..].to_vec()));
        }
        if buf.len() > 64 * 1024 {
            bail!("response headers too large");
        }
    }
    bail!("eof before HTTP headers")
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

async fn read_body(
    stream: &mut BridgeStream,
    headers: &[(String, String)],
    prefix: Vec<u8>,
) -> Result<Vec<u8>> {
    read_body_capped(stream, headers, prefix, MAX_SCALAR_BYTES).await
}

async fn read_body_capped(
    stream: &mut BridgeStream,
    headers: &[(String, String)],
    prefix: Vec<u8>,
    max_bytes: u32,
) -> Result<Vec<u8>> {
    if let Some(len) = header(headers, "content-length").and_then(|s| s.parse::<u64>().ok()) {
        if len > u64::from(max_bytes) {
            anyhow::bail!("payload_too_large: response body of {len} bytes exceeds {max_bytes}");
        }
    }
    let mut reader = body_reader_owned(stream, headers, prefix);
    let mut out = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        let n = reader.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&tmp[..n]);
        if out.len() > max_bytes as usize {
            anyhow::bail!(
                "payload_too_large: response body of {} bytes exceeds {max_bytes}",
                out.len()
            );
        }
    }
    Ok(out)
}

fn body_reader(
    stream: BridgeStream,
    headers: Vec<(String, String)>,
    prefix: Vec<u8>,
) -> Pin<Box<dyn AsyncRead + Send>> {
    let chunked = header(&headers, "transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false);
    let len = header(&headers, "content-length").and_then(|s| s.parse::<u64>().ok());
    if chunked {
        Box::pin(ChunkedBody {
            stream,
            prefix,
            state: ChunkState::Size,
            remain: 0,
        })
    } else if let Some(n) = len {
        if prefix.len() as u64 > n {
            return Box::pin(FailRead {
                err: Some(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "body exceeded Content-Length",
                )),
            });
        }
        Box::pin(ExactLength {
            inner: PrefixRead {
                prefix,
                rest: Box::pin(stream),
            },
            remaining: n,
        })
    } else {
        Box::pin(PrefixRead {
            prefix,
            rest: Box::pin(stream),
        })
    }
}

fn body_reader_owned<'a>(
    stream: &'a mut BridgeStream,
    headers: &[(String, String)],
    prefix: Vec<u8>,
) -> Pin<Box<dyn AsyncRead + Send + 'a>> {
    let chunked = header(headers, "transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false);
    let len = header(headers, "content-length").and_then(|s| s.parse::<u64>().ok());
    if chunked {
        Box::pin(ChunkedBody {
            stream,
            prefix,
            state: ChunkState::Size,
            remain: 0,
        })
    } else if let Some(n) = len {
        if prefix.len() as u64 > n {
            return Box::pin(FailRead {
                err: Some(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "body exceeded Content-Length",
                )),
            });
        }
        Box::pin(ExactLength {
            inner: PrefixRead {
                prefix,
                rest: Box::pin(stream),
            },
            remaining: n,
        })
    } else {
        Box::pin(PrefixRead {
            prefix,
            rest: Box::pin(stream),
        })
    }
}

struct FailRead {
    err: Option<std::io::Error>,
}

impl AsyncRead for FailRead {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Err(self.err.take().unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "body exceeded Content-Length",
            )
        })))
    }
}

struct ExactLength<R> {
    inner: PrefixRead<R>,
    remaining: u64,
}

impl<R: AsyncRead + Unpin> AsyncRead for ExactLength<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.remaining == 0 {
            return std::task::Poll::Ready(Ok(()));
        }
        let max = (self.remaining as usize).min(buf.remaining());
        let mut probe = vec![0u8; max];
        let mut tmp = tokio::io::ReadBuf::new(&mut probe);
        match Pin::new(&mut self.inner).poll_read(cx, &mut tmp) {
            std::task::Poll::Pending => std::task::Poll::Pending,
            std::task::Poll::Ready(Err(err)) => std::task::Poll::Ready(Err(err)),
            std::task::Poll::Ready(Ok(())) => {
                let n = tmp.filled().len();
                if n == 0 {
                    return std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "early EOF before Content-Length",
                    )));
                }
                buf.put_slice(&probe[..n]);
                self.remaining -= n as u64;
                std::task::Poll::Ready(Ok(()))
            }
        }
    }
}

struct PrefixRead<R> {
    prefix: Vec<u8>,
    rest: Pin<Box<R>>,
}

impl<R: AsyncRead + Unpin> AsyncRead for PrefixRead<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if !self.prefix.is_empty() {
            let n = self.prefix.len().min(buf.remaining());
            buf.put_slice(&self.prefix[..n]);
            self.prefix.drain(..n);
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.rest).poll_read(cx, buf)
    }
}

enum ChunkState {
    Size,
    Data,
    CrLfAfterData,
    Done,
}

struct ChunkedBody<S> {
    stream: S,
    prefix: Vec<u8>,
    state: ChunkState,
    remain: usize,
}

impl<S: AsyncRead + Unpin> ChunkedBody<S> {
    fn pull_prefix(&mut self, want: usize) -> Vec<u8> {
        let n = self.prefix.len().min(want);
        self.prefix.drain(..n).collect()
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for ChunkedBody<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::task::Poll;
        loop {
            match self.state {
                ChunkState::Done => return Poll::Ready(Ok(())),
                ChunkState::Size => {
                    if let Some(pos) = self.prefix.windows(2).position(|w| w == b"\r\n") {
                        let line = self.prefix.drain(..pos).collect::<Vec<_>>();
                        self.prefix.drain(..2);
                        let line = std::str::from_utf8(&line).unwrap_or("0");
                        let size = usize::from_str_radix(line.trim(), 16).unwrap_or(0);
                        if size == 0 {
                            self.state = ChunkState::Done;
                            continue;
                        }
                        self.remain = size;
                        self.state = ChunkState::Data;
                        continue;
                    }
                    let mut tmp = [0u8; 64];
                    let mut read_buf = tokio::io::ReadBuf::new(&mut tmp);
                    match Pin::new(&mut self.stream).poll_read(cx, &mut read_buf) {
                        Poll::Ready(Ok(())) => {
                            let n = read_buf.filled().len();
                            if n == 0 {
                                return Poll::Ready(Err(std::io::Error::new(
                                    std::io::ErrorKind::UnexpectedEof,
                                    "truncated chunked body",
                                )));
                            }
                            self.prefix.extend_from_slice(&tmp[..n]);
                        }
                        other => return other,
                    }
                }
                ChunkState::Data => {
                    if self.remain == 0 {
                        self.state = ChunkState::CrLfAfterData;
                        continue;
                    }
                    let want = self.remain.min(buf.remaining());
                    if !self.prefix.is_empty() {
                        let chunk = self.pull_prefix(want);
                        buf.put_slice(&chunk);
                        self.remain -= chunk.len();
                        return Poll::Ready(Ok(()));
                    }
                    let mut tmp = vec![0u8; want];
                    let mut read_buf = tokio::io::ReadBuf::new(&mut tmp);
                    match Pin::new(&mut self.stream).poll_read(cx, &mut read_buf) {
                        Poll::Ready(Ok(())) => {
                            let n = read_buf.filled().len();
                            if n == 0 {
                                return Poll::Ready(Err(std::io::Error::new(
                                    std::io::ErrorKind::UnexpectedEof,
                                    "truncated chunked body",
                                )));
                            }
                            buf.put_slice(&tmp[..n]);
                            self.remain -= n;
                            return Poll::Ready(Ok(()));
                        }
                        other => return other,
                    }
                }
                ChunkState::CrLfAfterData => {
                    if self.prefix.len() >= 2 {
                        self.prefix.drain(..2);
                        self.state = ChunkState::Size;
                        continue;
                    }
                    let mut tmp = [0u8; 2];
                    let mut read_buf = tokio::io::ReadBuf::new(&mut tmp);
                    match Pin::new(&mut self.stream).poll_read(cx, &mut read_buf) {
                        Poll::Ready(Ok(())) => {
                            if read_buf.filled().is_empty() {
                                return Poll::Ready(Err(std::io::Error::new(
                                    std::io::ErrorKind::UnexpectedEof,
                                    "truncated chunked body",
                                )));
                            }
                            self.prefix.extend_from_slice(read_buf.filled());
                        }
                        other => return other,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {

    /// An isolate error envelope keeps its code and details; anything else
    /// is not one.
    #[test]
    fn error_envelopes_keep_the_isolates_error() {
        let err = super::envelope_error(
            br#"{"id":null,"error":{"code":"rate_limited","message":"slow down","details":{"retryAfterMs":30000}}}"#,
        )
        .unwrap();
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::RateLimited);
        assert_eq!(err.retry_after(), Some(std::time::Duration::from_secs(30)));
        assert!(super::envelope_error(b"not json").is_none());
        assert!(super::envelope_error(br#"{"error":"text"}"#).is_none());
    }

    use super::*;
    use std::io::Cursor;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn exact_length_errors_on_early_eof() {
        let inner = PrefixRead {
            prefix: b"ab".to_vec(),
            rest: Box::pin(Cursor::new(Vec::<u8>::new())),
        };
        let mut r = ExactLength {
            inner,
            remaining: 10,
        };
        let mut buf = Vec::new();
        let err = r.read_to_end(&mut buf).await.expect_err("short body");
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn json_oversize_is_payload_too_large() {
        let http = BridgeHttp {
            addr: BridgeAddr::Tcp(1),
            token: "t".into(),
        };
        let huge = serde_json::json!({ "pad": "x".repeat(MAX_SCALAR_BYTES as usize + 8) });
        let err = http
            .json_post("/describe", &huge)
            .await
            .expect_err("oversize");
        assert!(err.to_string().contains("payload_too_large"), "{err}");
    }

    #[tokio::test]
    async fn json_response_oversize_is_payload_too_large() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let pad = "x".repeat(MAX_SCALAR_BYTES as usize + 32);
        let body = format!(r#"{{"pad":"{pad}"}}"#);
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = vec![0u8; 8192];
            let _ = sock.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        let http = BridgeHttp {
            addr: BridgeAddr::Tcp(port),
            token: "t".into(),
        };
        let err = http
            .json_post("/describe", &serde_json::json!({}))
            .await
            .expect_err("oversize response");
        assert!(err.to_string().contains("payload_too_large"), "{err}");
    }

    #[tokio::test]
    async fn truncated_chunked_is_unexpected_eof() {
        let mut r = ChunkedBody {
            stream: Cursor::new(Vec::<u8>::new()),
            prefix: b"5\r\nab".to_vec(),
            state: ChunkState::Size,
            remain: 0,
        };
        let mut buf = Vec::new();
        let err = r.read_to_end(&mut buf).await.expect_err("truncated");
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }
}
