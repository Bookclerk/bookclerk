//! Making sure it is this library's `bookclerkd` that gets the operator
//! token.
//!
//! The CLI calls the daemon on a loopback port, and while the daemon is
//! stopped any program on the computer can listen there instead. So every
//! request that carries the token is preceded by a challenge
//! (`POST /api/local/identity`) that only a daemon holding this library's
//! key can answer; see [`bookclerk_library::local_identity`].
//! [`with_operator_token`] is the one place the CLI adds the token to a
//! request, so no call can skip the proof.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use bookclerk_library::local_identity::{
    is_local_identity, IdentityChallenge, MAX_IDENTITY_ANSWER_BYTES,
};
use bookclerk_library::MasterKey;
use bookclerk_tls::ureq;

/// Longest a command waits for the proof. The daemon answers from memory, but
/// it may be busy decoding audio on a small computer.
const PROOF_TIMEOUT: Duration = Duration::from_secs(30);

/// The files directory this process works on, which names its node.
static FILES_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Says whose daemon may get the operator token: the one that runs on
/// `files_dir`. Called once, before any request; until then none may.
pub(crate) fn trust_daemon_of(files_dir: PathBuf) {
    // The same directory for the whole process.
    let _ = FILES_DIR.set(files_dir);
}

/// This computer's node id.
///
/// # Errors
///
/// [`IdentityError::NoNode`] when `node-identity.json` cannot be read.
fn this_node() -> Result<String, IdentityError> {
    let files_dir = FILES_DIR
        .get()
        .ok_or_else(|| IdentityError::NoNode("no files directory is known".into()))?;
    bookclerk_control_plane::node_identity(files_dir)
        .map(|node| node.node_id)
        .map_err(|err| IdentityError::NoNode(err.to_string()))
}

/// Why the operator token was not sent.
#[derive(Debug)]
pub(crate) enum IdentityError {
    /// Nothing answered on the port.
    Unreachable(ureq::Error),
    /// What answered at this address did not prove itself.
    NotThisLibrary(SocketAddr),
    /// The request does not go to a loopback address and port.
    NotLoopback,
    /// This process has no library key to check a proof with.
    NoKey(bookclerk_library::KeyError),
    /// This process does not know its node's id, for this reason.
    NoNode(String),
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(err) => write!(f, "bookclerkd is not reachable: {err}"),
            Self::NotThisLibrary(addr) => write!(
                f,
                "the operator token was not sent: what listens on {addr} did not prove that it \
                 is this library's bookclerkd. It may be another program, a bookclerkd with \
                 another library or files directory, or one behind a port mapping or tunnel"
            ),
            Self::NotLoopback => {
                f.write_str("the operator token goes only to a loopback address and port")
            }
            Self::NoKey(err) => write!(f, "the library key is not available: {err}"),
            Self::NoNode(err) => write!(f, "this node's identity is not available: {err}"),
        }
    }
}

impl std::error::Error for IdentityError {}

/// Adds the operator token to `request`, once the daemon the request goes
/// to has proven that it is this library's.
///
/// The proof is asked for again for every request: a port that was the
/// daemon's a minute ago need not be now.
///
/// # Arguments
///
/// * `request` - A request to `http://<loopback address>:<port>/…`.
/// * `token` - The operator token.
///
/// # Returns
///
/// The request with its `Authorization` header.
///
/// # Errors
///
/// When nothing answers there, when what answers is not this library's
/// daemon, or when the library key is not loaded. The token has not left
/// this process then.
pub(crate) fn with_operator_token<B>(
    request: ureq::RequestBuilder<B>,
    token: &str,
) -> Result<ureq::RequestBuilder<B>, IdentityError> {
    with_operator_token_within(request, token, PROOF_TIMEOUT)
}

/// Like [`with_operator_token`], waiting at most `timeout` for the proof.
///
/// # Errors
///
/// The same.
pub(crate) fn with_operator_token_within<B>(
    request: ureq::RequestBuilder<B>,
    token: &str,
    timeout: Duration,
) -> Result<ureq::RequestBuilder<B>, IdentityError> {
    let addr = request
        .uri_ref()
        .and_then(|uri| uri.authority())
        .and_then(|authority| authority.as_str().parse::<SocketAddr>().ok())
        .filter(|addr| addr.ip().is_loopback())
        .ok_or(IdentityError::NotLoopback)?;
    let key = bookclerk_library::require_master_key(None).map_err(IdentityError::NoKey)?;
    require_identity(addr, &key, &this_node()?, timeout)?;
    Ok(request.header("Authorization", format!("Bearer {token}")))
}

/// Asks what listens on `addr` to prove within `timeout` that it holds `key`
/// and runs as `node_id`.
///
/// # Errors
///
/// [`IdentityError::Unreachable`] when nothing answers in time,
/// [`IdentityError::NotThisLibrary`] for any answer but the proof.
fn require_identity(
    addr: SocketAddr,
    key: &MasterKey,
    node_id: &str,
    timeout: Duration,
) -> Result<(), IdentityError> {
    let challenge = IdentityChallenge::random();
    let answer = proof_agent()
        .post(format!("http://{addr}/api/local/identity"))
        .config()
        .timeout_global(Some(timeout))
        .build()
        .send_json(serde_json::json!({ "challenge": challenge.to_hex() }));
    let mut answer = match answer {
        Ok(answer) => answer,
        // An older daemon, or no Bookclerk at all.
        Err(ureq::Error::StatusCode(_)) => return Err(IdentityError::NotThisLibrary(addr)),
        Err(err) => return Err(IdentityError::Unreachable(err)),
    };
    let limit = u64::try_from(MAX_IDENTITY_ANSWER_BYTES).unwrap_or(u64::MAX);
    let body = answer
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|_| IdentityError::NotThisLibrary(addr))?;
    if is_local_identity(key, node_id, &challenge, addr, &body) {
        Ok(())
    } else {
        Err(IdentityError::NotThisLibrary(addr))
    }
}

/// The agent challenges go through: the same settings as every call to the
/// daemon.
fn proof_agent() -> ureq::Agent {
    /// The agent, built on first use.
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| crate::commands::daemon_cmd::build_daemon_agent(None))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::daemon_cmd::{build_daemon_agent, test_daemon};
    use std::net::TcpListener;

    /// A request to `addr` with the token, unless `addr` is not proven.
    fn request_to(addr: &str) -> Result<(), IdentityError> {
        let request = build_daemon_agent(None).get(format!("http://{addr}/api/status"));
        with_operator_token(request, "secret-operator-token").map(|_| ())
    }

    #[test]
    fn a_program_on_the_daemons_port_never_sees_the_token() {
        test_daemon::know_this_library();
        let replies: [fn(&str) -> String; 3] = [
            // Says yes to anything.
            |_| r#"{"status":"ok"}"#.to_owned(),
            // Sends the request back.
            |request| request.split_once("\r\n\r\n").unwrap().1.to_owned(),
            // Passed the challenge on to the real daemon on another port.
            |request| test_daemon::proof(request, "127.0.0.1:1".parse().unwrap()),
        ];
        for reply in replies {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server =
                bookclerk_config::task::thread(move || test_daemon::answer(&listener, reply));
            let refused = request_to(&addr.to_string()).unwrap_err();
            assert!(matches!(refused, IdentityError::NotThisLibrary(_)));
            assert!(refused.to_string().contains("was not sent"), "{refused}");
            assert!(!server.join().unwrap().contains("secret-operator-token"));
        }
    }

    #[test]
    fn a_stopped_daemon_is_unreachable() {
        test_daemon::know_this_library();
        // Port 9 (discard) is closed in test environments.
        let err = request_to("127.0.0.1:9").unwrap_err();
        assert!(matches!(err, IdentityError::Unreachable(_)), "{err}");
    }

    #[test]
    fn a_request_off_loopback_gets_no_token() {
        for addr in ["192.0.2.1:8787", "localhost:8787", "127.0.0.1"] {
            let err = request_to(addr).unwrap_err();
            assert!(matches!(err, IdentityError::NotLoopback), "{addr}: {err}");
        }
    }
}
