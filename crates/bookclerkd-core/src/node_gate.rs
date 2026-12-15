//! The node API's mount gate and transport check, shared by every route a
//! node or a clerk reaches: [`NodeApiGate`] says whether the node API is
//! mounted (the TLS listener that publishes it lives in the daemon), and
//! [`check_transport`] runs it and [`crate::node_transport::classify_transport`]
//! for a request.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::connect_info::ConnectInfo;
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_config::NodeApiMode;
use tokio::sync::watch;

use crate::api::AppState;
use crate::node_transport::{
    classify_transport, refused_response, ConnInfo, ListenerKind, LocalAddr, TransportConfig,
    TransportDecision,
};

/// The gate types, under the path the moved code names them by.
mod tls {
    pub(crate) use super::node_api_mounted;
    pub(crate) use super::NodeApiGate;
}

/// Whether the node API is being served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeApiStatus {
    /// The TLS listener has no certificate yet.
    Starting,
    /// Serving.
    Ready,
    /// The TLS listener could not start or obtain a certificate; the node
    /// API stays unmounted (ACME keeps retrying in the background).
    Failed,
}

/// Request extension every listener carries: whether the node API is
/// mounted, and the `[daemon.node_api]` mode it was started for. Modes
/// without a TLS listener are always mounted.
#[derive(Debug, Clone)]
pub struct NodeApiGate {
    /// Status published by the TLS listener (or fixed at start).
    pub status: watch::Receiver<NodeApiStatus>,
    /// The mode `start_with` ran for; a reloaded config naming another mode
    /// leaves the node API unmounted until the daemon restarts.
    pub mode: NodeApiMode,
    /// Canonical owner origin the TLS listener was started for (`acme` and
    /// `self_signed` only). Its certificate and the links already handed
    /// out name it, so a reload that changes it leaves the node API
    /// unmounted until a restart.
    pub origin: Option<String>,
}

impl NodeApiGate {
    /// A gate for `mode` fixed at `status`.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn fixed(mode: NodeApiMode, status: NodeApiStatus) -> Self {
        Self {
            status: watch::channel(status).1,
            mode,
            origin: None,
        }
    }

    /// True when `live` (the canonical owner origin in the current config)
    /// is the one this gate's listener was started for, or the mode has no
    /// TLS listener.
    #[must_use]
    pub fn origin_matches(&self, live: Option<&str>) -> bool {
        self.origin
            .as_deref()
            .is_none_or(|started| live == Some(started))
    }

    /// Current status.
    #[must_use]
    pub fn status(&self) -> NodeApiStatus {
        *self.status.borrow()
    }

    /// Waits until the status is no longer [`NodeApiStatus::Starting`].
    #[cfg(any(test, feature = "test-support"))]
    pub async fn settled(&mut self) -> NodeApiStatus {
        let _ = self
            .status
            .wait_for(|status| *status != NodeApiStatus::Starting)
            .await;
        self.status()
    }
}

/// True when the node API may serve a request in `mode` (the live config).
/// Modes with a TLS listener need a gate reporting
/// [`NodeApiStatus::Ready`]; a request without a gate is refused in those
/// modes (fail closed). A gate started for another mode means
/// `[daemon.node_api]` changed on reload: the listeners still match the old
/// mode, so the node API stays unmounted until a restart.
#[must_use]
pub fn node_api_mounted(mode: NodeApiMode, gate: Option<&NodeApiGate>) -> bool {
    if gate.is_some_and(|gate| gate.mode != mode) {
        return false;
    }
    match mode {
        NodeApiMode::Loopback | NodeApiMode::Proxy | NodeApiMode::Tunnel => true,
        NodeApiMode::Acme | NodeApiMode::SelfSigned => {
            gate.is_some_and(|gate| gate.status() == NodeApiStatus::Ready)
        }
    }
}

/// What the server recorded about the connection a request arrived on.
#[doc(hidden)]
pub async fn connection_info(state: &Arc<AppState>, parts: &mut Parts) -> ConnInfo {
    // The extractor (not a bare extension read) so a missing peer stays
    // `None` and tests' `MockConnectInfo` is honored.
    let peer = <ConnectInfo<SocketAddr> as axum::extract::FromRequestParts<Arc<AppState>>>::from_request_parts(parts, state)
        .await
        .ok()
        .map(|ConnectInfo(addr)| addr);
    ConnInfo {
        peer,
        local: parts
            .extensions
            .get::<LocalAddr>()
            .map(|LocalAddr(addr)| *addr),
        listener: parts
            .extensions
            .get::<ListenerKind>()
            .copied()
            .unwrap_or(ListenerKind::Plain),
    }
}

/// Checks that the node API is mounted ([`tls::node_api_mounted`], and the
/// owner origin is still the one the TLS listener started for), then
/// runs [`classify_transport`]. Answers 404 `node_api_unmounted` while a
/// TLS mode has no certificate, or 403 `transport_insecure` when the
/// connection is refused.
#[doc(hidden)]
pub async fn check_transport(
    state: &Arc<AppState>,
    parts: &mut Parts,
    what: &'static str,
) -> Result<(), Response> {
    let conn = connection_info(state, parts).await;
    let decision = {
        let cfg = state.config.read().await;
        let gate = parts.extensions.get::<tls::NodeApiGate>();
        let live_origin = bookclerk_node_proto::canonical_origin(
            &crate::origin::effective_origin_from_config(&cfg, None),
        );
        if !tls::node_api_mounted(cfg.daemon.node_api.mode, gate)
            || gate.is_some_and(|gate| !gate.origin_matches(live_origin.as_deref()))
        {
            return Err((
                StatusCode::NOT_FOUND,
                Json(crate::http_error::ErrorMessage::new("node_api_unmounted")),
            )
                .into_response());
        }
        classify_transport(&conn, &parts.headers, &TransportConfig::from_config(&cfg))
    };
    match decision {
        TransportDecision::Allowed(_) => Ok(()),
        TransportDecision::Refused(reason) => {
            tracing::warn!(
                peer = ?conn.peer,
                reason = reason.as_str(),
                what,
                "node API request refused: insecure transport"
            );
            Err(refused_response(reason))
        }
    }
}
