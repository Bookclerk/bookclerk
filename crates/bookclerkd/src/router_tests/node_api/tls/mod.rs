//! Router-driven tests of [`crate::node_api::tls`] (`bookclerkd_node::node_api::tls`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::node_api::tls`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_node::node_api::tls::*;

use super::transport::{ListenerKind, LocalAddr};
use crate::api::AppState;
use axum::serve::ListenerExt as _;
use axum::Extension;
use bookclerk_config::{Config, NodeApiMode};
use bookclerkd_core::node_gate::node_api_mounted;
use futures::StreamExt as _;
use rustls_acme::caches::DirCache;
use rustls_acme::{is_tls_alpn_challenge, AcmeConfig, EventOk};
use std::future::Future as _;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};
use tokio_rustls::rustls::crypto::CryptoProvider;
use tokio_rustls::rustls::pki_types::pem::PemObject as _;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::server::{Acceptor, ResolvesServerCert};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio_rustls::server::TlsStream;
use tokio_rustls::LazyConfigAcceptor;

mod tests;
