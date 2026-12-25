//! Daemon HTTP listen address list (`daemon.listen`).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One or more bind addresses for the HTTP control plane.
///
/// TOML accepts either a string or an array; we always serialize as an array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenAddrs(Vec<String>);

impl Default for ListenAddrs {
    fn default() -> Self {
        Self(vec!["127.0.0.1:8787".into(), "[::1]:8787".into()])
    }
}

impl ListenAddrs {
    /// Build from raw address strings, dropping empties; falls back to defaults
    /// when every entry is empty.
    #[must_use]
    pub fn new(addrs: Vec<String>) -> Self {
        let cleaned: Vec<String> = addrs
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if cleaned.is_empty() {
            Self::default()
        } else {
            Self(cleaned)
        }
    }

    /// Parse a single address or a comma-separated list
    /// (`127.0.0.1:8787,[::1]:8787`).
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn parse_list(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("daemon.listen must not be empty".into());
        }
        let parts: Vec<String> = if trimmed.contains(',') {
            trimmed
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        } else {
            vec![trimmed.to_string()]
        };
        let addrs = Self::new(parts);
        addrs.validate()?;
        Ok(addrs)
    }

    /// Configured bind strings in declaration order.
    #[must_use]
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    /// True when no bind addresses remain (should not occur after [`Self::new`]).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Comma-joined form for settings API / overrides.
    #[must_use]
    pub fn join_comma(&self) -> String {
        self.0.join(",")
    }

    /// Parse each entry as a [`SocketAddr`].
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn socket_addrs(&self) -> Result<Vec<SocketAddr>, String> {
        self.0
            .iter()
            .map(|s| {
                s.parse::<SocketAddr>()
                    .map_err(|err| format!("invalid listen address '{s}': {err}"))
            })
            .collect()
    }

    /// Validate every entry parses as a socket address.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn validate(&self) -> Result<(), String> {
        if self.0.is_empty() {
            return Err("daemon.listen must not be empty".into());
        }
        self.socket_addrs().map(|_| ())
    }

    /// Port used for tray `http://localhost:<port>` (first entry's port).
    #[must_use]
    pub fn ui_port(&self) -> u16 {
        self.socket_addrs()
            .ok()
            .and_then(|addrs| addrs.first().map(|a| a.port()))
            .unwrap_or(8787)
    }

    /// Distinct TCP ports from configured bind addresses.
    #[must_use]
    pub fn ports(&self) -> Vec<u16> {
        self.socket_addrs()
            .map(|addrs| {
                let mut ports: Vec<u16> = addrs.iter().map(SocketAddr::port).collect();
                ports.sort_unstable();
                ports.dedup();
                ports
            })
            .unwrap_or_else(|_| vec![self.ui_port()])
    }

    /// Whether any configured bind is loopback.
    #[must_use]
    pub fn has_loopback(&self) -> bool {
        self.socket_addrs()
            .map(|addrs| addrs.iter().any(|a| a.ip().is_loopback()))
            .unwrap_or(false)
    }

    /// Whether any configured bind is unspecified (`0.0.0.0` / `::`).
    #[must_use]
    pub fn has_unspecified(&self) -> bool {
        self.socket_addrs()
            .map(|addrs| addrs.iter().any(|a| a.ip().is_unspecified()))
            .unwrap_or(false)
    }

    /// The loopback address a client on this machine reaches the daemon on.
    ///
    /// A bind on `127.0.0.1` or `::1` is used as written, with its own port.
    /// Failing that, a wildcard bind (`0.0.0.0` / `::`) is reached on the
    /// loopback address of its family. Other loopback binds (`127.0.0.2`) do
    /// not count: the daemon's loopback-only routes accept only `localhost`,
    /// `127.0.0.1` and `::1` as their `Host`.
    ///
    /// # Returns
    ///
    /// The address, or `None` when the daemon has no such bind (or the set
    /// does not parse). Callers that send the operator token use this and
    /// send nothing when it is `None`, so the token never leaves the machine.
    #[must_use]
    pub fn loopback_addr(&self) -> Option<SocketAddr> {
        let addrs = self.socket_addrs().ok()?;
        let canonical = |ip: IpAddr| match ip {
            IpAddr::V4(v4) => v4 == Ipv4Addr::LOCALHOST,
            IpAddr::V6(v6) => v6 == Ipv6Addr::LOCALHOST,
        };
        if let Some(addr) = addrs.iter().find(|a| canonical(a.ip())) {
            return Some(*addr);
        }
        addrs.iter().find(|a| a.ip().is_unspecified()).map(|a| {
            let ip = match a.ip() {
                IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
            };
            SocketAddr::new(ip, a.port())
        })
    }

    /// The `http://localhost:<port>` origin a browser on this machine uses:
    /// the port of [`Self::loopback_addr`], or of the first bind when the
    /// daemon has no loopback bind.
    #[must_use]
    pub fn localhost_origin(&self) -> String {
        let port = self
            .loopback_addr()
            .map_or_else(|| self.ui_port(), |addr| addr.port());
        format!("http://localhost:{port}")
    }

    /// The URL the tray opens in a browser: `http://localhost:<port>` on the
    /// port of [`Self::loopback_addr`] when there is one; else the first
    /// concrete bind (bracketed IPv6 as needed).
    ///
    /// Not for a one-time sign-in code: another program may hold one of the
    /// addresses, so the daemon says where those go.
    #[must_use]
    pub fn tray_base_url(&self) -> String {
        if self.loopback_addr().is_some() {
            return self.localhost_origin();
        }
        match self.socket_addrs().ok().and_then(|a| a.into_iter().next()) {
            Some(addr) => format!("http://{addr}"),
            None => self.localhost_origin(),
        }
    }
}

impl fmt::Display for ListenAddrs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.join_comma())
    }
}

impl FromStr for ListenAddrs {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_list(s)
    }
}

impl From<&str> for ListenAddrs {
    fn from(value: &str) -> Self {
        Self::parse_list(value).unwrap_or_default()
    }
}

impl Serialize for ListenAddrs {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ListenAddrs {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ListenVisitor;

        impl<'de> Visitor<'de> for ListenVisitor {
            type Value = ListenAddrs;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a socket address string or an array of them")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                ListenAddrs::parse_list(v).map_err(E::custom)
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                self.visit_str(&v)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut out = Vec::new();
                while let Some(s) = seq.next_element::<String>()? {
                    let t = s.trim();
                    if !t.is_empty() {
                        out.push(t.to_string());
                    }
                }
                let addrs = ListenAddrs::new(out);
                addrs.validate().map_err(de::Error::custom)?;
                Ok(addrs)
            }
        }

        deserializer.deserialize_any(ListenVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_dual_loopback() {
        let d = ListenAddrs::default();
        assert_eq!(d.as_slice(), ["127.0.0.1:8787", "[::1]:8787"]);
        assert_eq!(d.ui_port(), 8787);
        assert_eq!(d.ports(), vec![8787]);
        assert!(d.has_loopback());
        assert_eq!(d.tray_base_url(), "http://localhost:8787");
    }

    #[test]
    fn parse_comma_separated() {
        let a = ListenAddrs::parse_list("0.0.0.0:9000,[::]:9000").unwrap();
        assert_eq!(a.as_slice(), ["0.0.0.0:9000", "[::]:9000"]);
        assert!(!a.has_loopback());
        assert!(a.has_unspecified());
        assert_eq!(a.tray_base_url(), "http://localhost:9000");
    }

    #[test]
    fn the_loopback_addr_keeps_its_own_port() {
        let addr = |list: &str| {
            ListenAddrs::from(list)
                .loopback_addr()
                .map(|a| a.to_string())
        };
        assert_eq!(
            addr("192.168.1.5:9000,127.0.0.1:8787").as_deref(),
            Some("127.0.0.1:8787")
        );
        assert_eq!(addr("[::1]:8790").as_deref(), Some("[::1]:8790"));
        assert_eq!(addr("0.0.0.0:9000").as_deref(), Some("127.0.0.1:9000"));
        assert_eq!(addr("[::]:9001").as_deref(), Some("[::1]:9001"));
        assert_eq!(
            addr("192.168.1.5:9000,[::]:9001").as_deref(),
            Some("[::1]:9001")
        );
    }

    #[test]
    fn the_localhost_origin_names_the_loopback_port() {
        let origin = |list: &str| ListenAddrs::from(list).localhost_origin();
        assert_eq!(
            origin("192.168.1.5:9000,127.0.0.1:8787"),
            "http://localhost:8787"
        );
        assert_eq!(
            origin("192.168.1.5:9000,0.0.0.0:9001"),
            "http://localhost:9001"
        );
        // Nothing listens on loopback: the first bind's port, as before.
        assert_eq!(origin("192.168.1.5:9000"), "http://localhost:9000");
    }

    #[test]
    fn a_daemon_off_loopback_has_no_loopback_addr() {
        assert_eq!(ListenAddrs::from("192.168.1.5:9000").loopback_addr(), None);
        assert_eq!(
            ListenAddrs::from("[2001:db8::1]:9000").loopback_addr(),
            None
        );
        // Loopback-only routes accept only localhost, 127.0.0.1 and ::1 as Host.
        assert_eq!(ListenAddrs::from("127.0.0.2:8787").loopback_addr(), None);
    }

    #[test]
    fn the_tray_url_uses_the_loopback_bind_port() {
        let mixed = ListenAddrs::from("192.168.1.5:9000,127.0.0.1:8787");
        assert_eq!(mixed.tray_base_url(), "http://localhost:8787");
        let remote = ListenAddrs::from("192.168.1.5:9000");
        assert_eq!(remote.tray_base_url(), "http://192.168.1.5:9000");
    }

    #[test]
    fn toml_string_and_array() {
        #[derive(Deserialize)]
        struct Wrap {
            listen: ListenAddrs,
        }
        let s: Wrap = toml::from_str(r#"listen = "127.0.0.1:1""#).unwrap();
        assert_eq!(s.listen.as_slice(), ["127.0.0.1:1"]);
        let a: Wrap = toml::from_str(r#"listen = ["127.0.0.1:2", "[::1]:2"]"#).unwrap();
        assert_eq!(a.listen.as_slice(), ["127.0.0.1:2", "[::1]:2"]);
    }
}
