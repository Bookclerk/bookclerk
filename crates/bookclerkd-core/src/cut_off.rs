//! Connections a listener can end from its side.
//!
//! `axum::serve` runs every connection in a task of its own that outlives
//! the listener: a graceful shutdown asks each to finish, and nothing ends
//! one that doesn't. That is fine for a process about to exit. A desktop
//! app that stops being a branch keeps running, so it wraps its connections
//! in [`CutStream`]s and cuts off what is still open once their time is up,
//! WebSockets included.

use std::future::Future as _;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

/// Fires when the connection is cut off.
type Cut = Pin<Box<WaitForCancellationFutureOwned>>;

/// A connection that fails every read and write once its token is
/// cancelled, which makes the HTTP server drop it.
pub struct CutStream<S> {
    /// The connection.
    inner: S,
    /// The token, watched by the task that reads and by the one that writes
    /// (an upgraded connection may have one of each). `None` never cuts.
    cut: Option<(Cut, Cut)>,
}

impl<S> CutStream<S> {
    /// Wraps `inner`, cut off when `cut` is cancelled; never, given `None`.
    pub fn new(inner: S, cut: Option<&CancellationToken>) -> Self {
        let watch = |token: &CancellationToken| Box::pin(token.clone().cancelled_owned());
        Self {
            inner,
            cut: cut.map(|token| (watch(token), watch(token))),
        }
    }

    /// The connection itself.
    pub fn get_ref(&self) -> &S {
        &self.inner
    }

    /// Fails once the connection is cut off, else wakes the reading task
    /// when it is.
    fn check_read(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        self.cut
            .as_mut()
            .map_or(Ok(()), |(reading, _)| check(reading, cx))
    }

    /// Fails once the connection is cut off, else wakes the writing task
    /// when it is.
    fn check_write(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        self.cut
            .as_mut()
            .map_or(Ok(()), |(_, writing)| check(writing, cx))
    }
}

/// Fails once `cut` fired, else registers the task to be woken by it.
fn check(cut: &mut Cut, cx: &mut Context<'_>) -> std::io::Result<()> {
    match cut.as_mut().poll(cx) {
        // Never polled again after this: the server drops the stream, and
        // a cancelled token's future answers the same if it is.
        Poll::Ready(()) => Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            "the server stopped",
        )),
        Poll::Pending => Ok(()),
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for CutStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.check_read(cx)?;
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CutStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.check_write(cx)?;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        self.check_write(cx)?;
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.check_write(cx)?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.check_write(cx)?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A TCP listener whose connections are cut off with its token.
pub struct CutListener {
    /// The bound listener.
    tcp: TcpListener,
    /// Cancelled to cut off every connection accepted; `None` never does.
    cut: Option<CancellationToken>,
}

impl CutListener {
    /// Wraps `tcp`, whose connections end when `cut` is cancelled; never,
    /// given `None`.
    #[must_use]
    pub fn new(tcp: TcpListener, cut: Option<CancellationToken>) -> Self {
        Self { tcp, cut }
    }
}

impl axum::serve::Listener for CutListener {
    type Io = CutStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        // axum's own listener retries failed accepts.
        let (stream, peer) = axum::serve::Listener::accept(&mut self.tcp).await;
        (CutStream::new(stream, self.cut.as_ref()), peer)
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::CutStream;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn a_cut_wakes_a_waiting_read_and_fails_later_writes() {
        let (near, mut far) = tokio::io::duplex(64);
        let token = CancellationToken::new();
        let mut stream = CutStream::new(near, Some(&token));
        stream.write_all(b"before").await.unwrap();
        let mut seen = [0; 6];
        far.read_exact(&mut seen).await.unwrap();
        assert_eq!(&seen, b"before");

        let mut buf = [0; 1];
        let (read, ()) = tokio::join!(stream.read(&mut buf), async {
            tokio::task::yield_now().await;
            token.cancel();
        });
        let aborted = std::io::ErrorKind::ConnectionAborted;
        assert_eq!(read.unwrap_err().kind(), aborted);
        assert_eq!(stream.write(b"x").await.unwrap_err().kind(), aborted);
        assert_eq!(stream.flush().await.unwrap_err().kind(), aborted);
    }

    #[tokio::test]
    async fn without_a_token_nothing_is_cut() {
        let (near, mut far) = tokio::io::duplex(64);
        let mut stream = CutStream::new(near, None);
        far.write_all(b"hi").await.unwrap();
        let mut seen = [0; 2];
        stream.read_exact(&mut seen).await.unwrap();
        assert_eq!(&seen, b"hi");
        stream.shutdown().await.unwrap();
    }
}
