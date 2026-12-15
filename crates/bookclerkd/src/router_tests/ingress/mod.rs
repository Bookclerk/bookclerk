//! Router-driven tests of [`crate::ingress`] (`bookclerkd_node::ingress`): they build
//! the daemon's router or its test state, so they stay in the daemon.
//! Under `cfg(test)` this module is `crate::ingress`.

#![allow(unused_imports)]

pub(crate) use bookclerkd_node::ingress::*;

use crate::api::AppState;
use crate::node_api::transport::ListenerKind;
use async_trait::async_trait;
use axum::body::{Body, HttpBody};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{header, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use bookclerk_library::control_plane::{
    ingress_settings, record_started, ConfigActor, IngressExposure, IngressSettings, OriginReport,
    PluginInstanceId,
};
use bookclerk_node_proto::{normalize_tunnel_path, tunnel_refusal, TunnelExposure, TunnelRefusal};
use bookclerk_plugin_abi::origin::CheckedOriginRequest;
use bookclerk_plugin_abi::{IngressStarted, Origin, OriginHeader, OriginReply, PluginError};
use bookclerk_plugin_host::{IngressHost, LibraryOrigin, OriginUpgrade};
use futures::StreamExt as _;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, OnceLock, Weak};
use tokio::io::AsyncRead;
use tower_service::Service as _;

mod tests;
