//! `bookclerk daemon` — thin HTTP client for bookclerkd.

use bookclerk_config::Config;
use bookclerk_library::{resolve_operator_token, rotate_operator_token, ResolveOperatorToken};
use bookclerk_tls::ureq;
use clap::Subcommand;
use serde_json::Value;

use crate::daemon_identity::{with_operator_token, IdentityError};
use crate::format_out::{emit, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk daemon` verbs that call bookclerkd or manage the operator token.
pub enum DaemonCommand {
    /// GET /health
    Health,
    /// GET /status (or /api/status)
    Status,
    /// POST /scan (or /api/library/scan)
    Scan {
        #[arg(long)]
        /// Optional account id forwarded in the scan JSON body.
        account: Option<String>,
    },
    /// POST /acquire (or /api/library/acquire)
    Acquire {
        #[arg(long)]
        /// Optional product id (ASIN/ISBN) forwarded in the acquire JSON body.
        asin: Option<String>,
        #[arg(long)]
        /// Optional account id forwarded in the acquire JSON body.
        account: Option<String>,
    },
    /// GET /jobs (or /api/jobs)
    Jobs,
    /// Show or rotate the operator API token (DB-backed; env override wins).
    Token {
        #[command(subcommand)]
        /// Nested token verb; omitted defaults to [`TokenCommand::Show`].
        command: Option<TokenCommand>,
    },
}

#[derive(Debug, Subcommand)]
/// Operator-token subcommands: print the effective token or mint a new one.
pub enum TokenCommand {
    /// Print the current effective operator token (default).
    Show,
    /// Mint a new token, store it in encrypted_secrets, and reload the daemon when reachable.
    Rotate,
}

/// Dispatches a daemon verb: token ops stay local; others call the control plane.
pub async fn run(
    command: DaemonCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    if let DaemonCommand::Token { command } = command {
        return run_token(command.unwrap_or(TokenCommand::Show), config, format).await;
    }

    // Health sends no token, so it needs none and may reach a daemon off
    // loopback; every other verb sends the token when auth is on.
    let token = if matches!(command, DaemonCommand::Health) {
        None
    } else {
        operator_bearer(config).await?
    };
    let base = daemon_base_url(config, token.as_deref())?;
    match command {
        DaemonCommand::Health => {
            let v = get_json_async(&format!("{base}/health"), None).await?;
            emit(format, &v, || {
                println!("{}", v["status"].as_str().unwrap_or("ok"));
            })
        }
        DaemonCommand::Status => {
            let v = get_json_async(&format!("{base}/api/status"), token.as_deref()).await?;
            emit(format, &v, || {
                println!(
                    "accounts={} books={} acquired={} pending={} error={} in_progress={} listen={} storage={} auth_enabled={}",
                    v["accounts"],
                    v["books"],
                    v["acquired"],
                    v["pending"],
                    v["error"],
                    v["in_progress"],
                    v["listen"].as_str().unwrap_or("-"),
                    v["storage_backend"].as_str().unwrap_or("-"),
                    v["auth_enabled"],
                );
            })
        }
        DaemonCommand::Scan { account } => {
            let body = serde_json::json!({ "account": account });
            let v = post_json_async(&format!("{base}/api/library/scan"), body, token.as_deref())
                .await?;
            emit(format, &v, || {
                println!(
                    "ok={} job_id={} {}",
                    v["ok"],
                    v["job_id"].as_str().unwrap_or("-"),
                    v["message"].as_str().unwrap_or("")
                );
            })
        }
        DaemonCommand::Acquire { asin, account } => {
            let body = serde_json::json!({ "asin": asin, "account": account });
            let v = post_json_async(
                &format!("{base}/api/library/acquire"),
                body,
                token.as_deref(),
            )
            .await?;
            emit(format, &v, || {
                println!(
                    "ok={} job_id={} {}",
                    v["ok"],
                    v["job_id"].as_str().unwrap_or("-"),
                    v["message"].as_str().unwrap_or("")
                );
            })
        }
        DaemonCommand::Jobs => {
            let v = get_json_async(&format!("{base}/api/jobs"), token.as_deref()).await?;
            emit(format, &v, || {
                let jobs = v.as_array().cloned().unwrap_or_default();
                if jobs.is_empty() {
                    println!("no jobs");
                    return;
                }
                for job in jobs {
                    println!(
                        "{} kind={} status={} {}",
                        job["id"].as_str().unwrap_or("-"),
                        job["kind"].as_str().unwrap_or("-"),
                        job["status"].as_str().unwrap_or("-"),
                        job["detail"].as_str().unwrap_or("")
                    );
                }
            })
        }
        DaemonCommand::Token { .. } => unreachable!(),
    }
}

/// Shows or rotates the operator token; rotate also tries `POST /api/config/reload`.
async fn run_token(
    command: TokenCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    if !config.daemon.auth.enabled {
        anyhow::bail!("daemon.auth.enabled is false; operator token is not required");
    }
    let store = crate::registry::open_library(config).await?;

    match command {
        TokenCommand::Show => {
            let Some((token, how)) = resolve_operator_token(config, store.db(), false).await?
            else {
                anyhow::bail!(
                    "no operator token available; start bookclerkd once to mint one, \
                     or set BOOKCLERK_OPERATOR_TOKEN"
                );
            };
            let source = match how {
                ResolveOperatorToken::Env => "env",
                ResolveOperatorToken::Database => "database",
                ResolveOperatorToken::LegacyFile => "legacy-file",
                ResolveOperatorToken::Generated => "generated",
            };
            emit(
                format,
                &serde_json::json!({ "token": token, "source": source }),
                || {
                    crate::format_out::line(&token);
                },
            )
        }
        TokenCommand::Rotate => {
            let mut reload_error: Option<String> = None;
            // Rotating is the way out of a stored token this build refuses
            // (too short, or sealed so it can't be read), so one only costs
            // the reload.
            let old_bearer = match resolve_operator_token(config, store.db(), false).await {
                Ok(old) => old.map(|(token, _)| token),
                Err(err) => {
                    reload_error = Some(err.to_string());
                    None
                }
            };
            let token = rotate_operator_token(store.db()).await?;
            let mut reloaded = false;
            if let Some(old) = old_bearer.as_deref() {
                // The token is already rotated: a daemon the CLI may not
                // call is a reload error to report, not a reason to lose it.
                let reload = match daemon_base_url(config, Some(old)) {
                    Ok(base) => {
                        post_json_async(
                            &format!("{base}/api/config/reload"),
                            serde_json::json!({}),
                            Some(old),
                        )
                        .await
                    }
                    Err(err) => Err(err),
                };
                match reload {
                    Ok(_) => reloaded = true,
                    Err(err) => reload_error = Some(err.to_string()),
                }
            }
            emit(
                format,
                &serde_json::json!({
                    "token": token,
                    "reloaded": reloaded,
                    "reload_error": reload_error,
                    "note": "previous sessions are invalidated after a successful reload",
                }),
                || {
                    crate::format_out::line(&token);
                    if reloaded {
                        eprintln!("bookclerk: daemon reloaded with the new operator token");
                    } else if let Some(err) = &reload_error {
                        eprintln!(
                            "bookclerk: token rotated in the database, but daemon reload failed \
                             ({err}); send SIGHUP or POST /api/config/reload after restart"
                        );
                    } else {
                        eprintln!(
                            "bookclerk: token rotated in the database; reload or restart \
                             bookclerkd to apply it"
                        );
                    }
                },
            )
        }
    }
}

/// HTTP origin the CLI calls bookclerkd on.
///
/// A call that carries the operator token (`bearer` is `Some`) goes only
/// to the daemon's loopback bind ([`ListenAddrs::loopback_addr`]): `http://`
/// `127.0.0.1` or `[::1]`, with that bind's own port, straight to the socket
/// (see [`daemon_agent`]). A daemon that listens only on other addresses is
/// refused rather than sent the token over plain HTTP, and the daemon there
/// proves itself first ([`with_operator_token`]). A call without a
/// token (`daemon health`, or operator auth off) uses the same loopback
/// address when there is one, and otherwise the first concrete bind.
///
/// # Arguments
///
/// * `config` - The CLI's configuration, for `daemon.listen`.
/// * `bearer` - The operator token the call will send, if any.
///
/// # Errors
///
/// Fails when `bearer` is `Some` and `daemon.listen` has no `127.0.0.1`,
/// `::1` or wildcard bind.
///
/// [`ListenAddrs::loopback_addr`]: bookclerk_config::ListenAddrs::loopback_addr
pub(crate) fn daemon_base_url(config: &Config, bearer: Option<&str>) -> anyhow::Result<String> {
    let listen = &config.daemon.listen;
    if let Some(addr) = listen.loopback_addr() {
        return Ok(format!("http://{addr}"));
    }
    anyhow::ensure!(
        bearer.is_none(),
        "bookclerkd listens on no loopback address (daemon.listen = {listen}); the CLI \
         sends the operator token only to 127.0.0.1 or ::1 so it stays on this \
         machine. Add a 127.0.0.1, ::1 or wildcard bind to daemon.listen"
    );
    Ok(listen.tray_base_url())
}

/// Builds an agent for calls to bookclerkd: the hosts' TLS settings, no
/// proxy, no redirects, and `timeout` for each whole call (`None`: none).
///
/// Ignoring `HTTP_PROXY` / `ALL_PROXY` keeps the Bearer header on the
/// loopback socket [`daemon_base_url`] names; refusing redirects keeps a
/// request from being sent on anywhere else. The daemon wake
/// ([`crate::daemon_wake`]) builds its agent here too.
pub(crate) fn build_daemon_agent(timeout: Option<std::time::Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(bookclerk_tls::ureq_tls_config())
        .proxy(None)
        .max_redirects(0)
        .timeout_global(timeout)
        .build()
        .new_agent()
}

/// The agent every CLI call to bookclerkd goes through (see
/// [`build_daemon_agent`]), with no overall timeout: uploads stream files.
pub(crate) fn daemon_agent() -> ureq::Agent {
    /// The agent, built on first use.
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| build_daemon_agent(None)).clone()
}

/// Print a loopback operator sign-in URL (requires a running daemon).
///
/// Uses the same `POST /api/auth/tray-handoff/prepare` ticket as the tray Copy
/// sign-in link. Does not print the durable operator token.
pub async fn run_login(config: &Config, format: OutputFormat) -> anyhow::Result<()> {
    if !config.daemon.auth.enabled {
        anyhow::bail!("daemon.auth.enabled is false; a sign-in link is not required");
    }
    let token = operator_bearer(config).await?;
    let base = daemon_base_url(config, token.as_deref())?;
    let prepare_url = format!("{base}/api/auth/tray-handoff/prepare");
    let body = post_prepare_async(&prepare_url, token.as_deref()).await?;
    let (code, expires_in_secs) = parse_prepare_response(&body)?;
    // The daemon says where: `localhost` only while nobody else can listen
    // on one of its addresses.
    let origin = body
        .get("origin")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("bookclerkd listens on no loopback address"))?;
    let url = sign_in_url(origin, &code);
    emit(
        format,
        &serde_json::json!({ "url": url, "expires_in_secs": expires_in_secs }),
        || {
            println!("{url}");
        },
    )
}

/// `GET /api/auth/tray-handoff?code=` URL on the daemon's tray/loopback origin.
fn sign_in_url(base: &str, code: &str) -> String {
    format!(
        "{}/api/auth/tray-handoff?code={code}",
        base.trim_end_matches('/')
    )
}

/// Read the one-time code and advertised TTL from a prepare JSON body.
fn parse_prepare_response(v: &Value) -> anyhow::Result<(String, u64)> {
    let code = v.get("code").and_then(Value::as_str).unwrap_or("").trim();
    anyhow::ensure!(!code.is_empty(), "daemon returned an empty handoff code");
    let expires = v
        .get("expires_in_secs")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0)
        .unwrap_or(bookclerk_config::TRAY_HANDOFF_TTL_SECS_DEFAULT)
        .clamp(
            bookclerk_config::TRAY_HANDOFF_TTL_SECS_MIN,
            bookclerk_config::TRAY_HANDOFF_TTL_SECS_MAX,
        );
    Ok((code.to_string(), expires))
}

/// Runs a blocking prepare POST on a worker thread and parses the JSON body.
async fn post_prepare_async(url: &str, bearer: Option<&str>) -> anyhow::Result<Value> {
    let url = url.to_string();
    let bearer = bearer.map(str::to_owned);
    bookclerk_config::task::spawn_blocking(move || post_prepare(&url, bearer.as_deref()))
        .await
        .map_err(|err| anyhow::anyhow!("daemon POST join: {err}"))?
}

/// Synchronous prepare POST; maps 403 / connection failures to operator-facing errors.
fn post_prepare(url: &str, bearer: Option<&str>) -> anyhow::Result<Value> {
    let mut req = crate::cli_trace::traced(daemon_agent().post(url))
        .header("Content-Type", "application/json");
    if let Some(token) = bearer {
        req = with_operator_token(req, token).map_err(|err| match err {
            IdentityError::Unreachable(err) => map_prepare_error(err, url),
            other => other.into(),
        })?;
    }
    let mut response = req
        .send_json(serde_json::json!({}))
        .map_err(|err| map_prepare_error(err, url))?;
    if response.status().as_u16() == 204 {
        anyhow::bail!("daemon.auth.enabled is false; a sign-in link is not required");
    }
    response
        .body_mut()
        .read_json()
        .map_err(|err| anyhow::anyhow!("daemon JSON: {err}"))
}

/// Turn a ureq prepare failure into a clear "daemon down" or "not loopback" error.
fn map_prepare_error(err: ureq::Error, url: &str) -> anyhow::Error {
    match err {
        ureq::Error::StatusCode(403) => anyhow::anyhow!(
            "sign-in link refused (403): prepare requires a direct loopback connection to {url}"
        ),
        ureq::Error::StatusCode(code) => anyhow::anyhow!("daemon POST {url}: HTTP {code}"),
        other => anyhow::anyhow!(
            "daemon is not running at {url} ({other}); start bookclerkd then retry `bookclerk login`"
        ),
    }
}

/// Resolves the operator bearer when daemon auth is enabled; missing tokens fail closed.
pub(crate) async fn operator_bearer(config: &Config) -> anyhow::Result<Option<String>> {
    if !config.daemon.auth.enabled {
        return Ok(None);
    }
    let store = crate::registry::open_library(config).await?;
    match resolve_operator_token(config, store.db(), false).await? {
        Some((token, _)) => Ok(Some(token)),
        None => anyhow::bail!(
            "daemon auth is enabled but no operator token is available; set \
             BOOKCLERK_OPERATOR_TOKEN or run `bookclerk daemon token` after starting bookclerkd"
        ),
    }
}

/// Runs a blocking GET on a worker thread and parses the JSON body.
pub(crate) async fn get_json_async(url: &str, bearer: Option<&str>) -> anyhow::Result<Value> {
    let url = url.to_string();
    let bearer = bearer.map(str::to_owned);
    bookclerk_config::task::spawn_blocking(move || get_json(&url, bearer.as_deref()))
        .await
        .map_err(|err| anyhow::anyhow!("daemon GET join: {err}"))?
}

/// Runs a blocking JSON POST on a worker thread and parses the JSON body.
pub(crate) async fn post_json_async(
    url: &str,
    body: Value,
    bearer: Option<&str>,
) -> anyhow::Result<Value> {
    let url = url.to_string();
    let bearer = bearer.map(str::to_owned);
    bookclerk_config::task::spawn_blocking(move || post_json(&url, body, bearer.as_deref()))
        .await
        .map_err(|err| anyhow::anyhow!("daemon POST join: {err}"))?
}

/// Synchronous GET against bookclerkd, attaching a bearer token when present.
fn get_json(url: &str, bearer: Option<&str>) -> anyhow::Result<Value> {
    let mut req = crate::cli_trace::traced(daemon_agent().get(url));
    if let Some(token) = bearer {
        req = with_operator_token(req, token)?;
    }
    let mut response = req
        .call()
        .map_err(|err| anyhow::anyhow!("daemon GET {url}: {err}"))?;
    response
        .body_mut()
        .read_json()
        .map_err(|err| anyhow::anyhow!("daemon JSON: {err}"))
}

/// Synchronous JSON POST against bookclerkd (`Content-Type: application/json`).
fn post_json(url: &str, body: Value, bearer: Option<&str>) -> anyhow::Result<Value> {
    let mut req = crate::cli_trace::traced(daemon_agent().post(url))
        .header("Content-Type", "application/json");
    if let Some(token) = bearer {
        req = with_operator_token(req, token)?;
    }
    let mut response = req
        .send_json(&body)
        .map_err(|err| anyhow::anyhow!("daemon POST {url}: {err}"))?;
    response
        .body_mut()
        .read_json()
        .map_err(|err| anyhow::anyhow!("daemon JSON: {err}"))
}

/// A one-request stand-in for bookclerkd that the CLI's command tests call.
#[cfg(test)]
pub(crate) mod test_daemon {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};

    /// Listens on `127.0.0.1`, answers one request with `200` and `body`
    /// (JSON), and returns the address plus a handle that yields the raw
    /// request it received.
    pub(crate) fn serve_once(body: &'static str) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = bookclerk_config::task::thread(move || answer(&listener, |_| body.to_owned()));
        (addr, handle)
    }

    /// Like [`serve_once`], after first proving itself as this library's
    /// daemon, as a call that carries the operator token asks.
    pub(crate) fn serve_once_proven(
        body: &'static str,
    ) -> (SocketAddr, std::thread::JoinHandle<String>) {
        know_this_library();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = bookclerk_config::task::thread(move || {
            answer(&listener, |request| {
                assert!(request.starts_with("POST /api/local/identity "));
                assert!(!request.to_ascii_lowercase().contains("authorization:"));
                proof(request, addr)
            });
            answer(&listener, |_| body.to_owned())
        });
        (addr, handle)
    }

    /// Gives this process a library key and a node id, as opening a library
    /// does.
    pub(crate) fn know_this_library() {
        bookclerk_library::master_key::ensure_shared_test_dek();
        node_id();
    }

    /// The test node's id, in a files directory that lives as long as the
    /// process.
    fn node_id() -> &'static str {
        static NODE: std::sync::OnceLock<(tempfile::TempDir, String)> = std::sync::OnceLock::new();
        let (_, id) = NODE.get_or_init(|| {
            let files = tempfile::tempdir().unwrap();
            let node = bookclerk_control_plane::load_or_create_node_identity(files.path()).unwrap();
            crate::daemon_identity::trust_daemon_of(files.path().to_path_buf());
            (files, node.node_id)
        });
        id
    }

    /// The daemon's answer to the challenge in `request`, for a daemon
    /// reached at `at`.
    pub(crate) fn proof(request: &str, at: SocketAddr) -> String {
        use bookclerk_library::local_identity::{prove_local_identity, IdentityChallenge};

        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        let challenge = IdentityChallenge::parse(body["challenge"].as_str().unwrap()).unwrap();
        let key = bookclerk_library::require_master_key(None).unwrap();
        serde_json::json!({ "proof": prove_local_identity(&key, node_id(), &challenge, at) })
            .to_string()
    }

    /// Answers one connection's request with `200` and the JSON `reply`
    /// makes of it.
    ///
    /// # Returns
    ///
    /// The raw request.
    pub(crate) fn answer(listener: &TcpListener, reply: impl FnOnce(&str) -> String) -> String {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        // Read the head, then any body its Content-Length announces.
        loop {
            let n = stream.read(&mut buf).unwrap();
            request.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&request).to_string();
            if let Some(head_end) = text.find("\r\n\r\n") {
                let length = text[..head_end]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if request.len() >= head_end + 4 + length {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        let request = String::from_utf8_lossy(&request).to_string();
        let body = reply(&request);
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
        request
    }

    /// A configuration with operator auth off whose daemon listens on `addr`.
    pub(crate) fn config_for(addr: SocketAddr) -> bookclerk_config::Config {
        let mut config = bookclerk_config::Config::default();
        config.daemon.auth.enabled = false;
        config.daemon.listen = bookclerk_config::ListenAddrs::from(addr.to_string().as_str());
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_and_scan_reach_the_loopback_daemon() {
        let (addr, server) = test_daemon::serve_once(r#"{"status":"ok"}"#);
        run(
            DaemonCommand::Health,
            &test_daemon::config_for(addr),
            OutputFormat::Json,
        )
        .await
        .unwrap();
        assert!(server.join().unwrap().starts_with("GET /health "));

        let (addr, server) = test_daemon::serve_once(r#"{"job_id":"j1"}"#);
        run(
            DaemonCommand::Scan { account: None },
            &test_daemon::config_for(addr),
            OutputFormat::Json,
        )
        .await
        .unwrap();
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /api/library/scan "), "{request}");
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
    }

    #[test]
    fn the_prepare_call_carries_the_token_to_loopback() {
        let (addr, server) = test_daemon::serve_once_proven(r#"{"code":"abc"}"#);
        let body = post_prepare(
            &format!("http://{addr}/api/auth/tray-handoff/prepare"),
            Some("secret-operator-token"),
        )
        .unwrap();
        assert_eq!(body["code"], "abc");
        let request = server.join().unwrap();
        assert!(
            request.contains("Bearer secret-operator-token"),
            "{request}"
        );
    }

    /// A configuration whose daemon listens on `listen`.
    fn config_listening_on(listen: &str) -> Config {
        let mut config = Config::default();
        config.daemon.listen = bookclerk_config::ListenAddrs::from(listen);
        config
    }

    #[test]
    fn the_cli_calls_the_daemon_on_its_loopback_bind() {
        let base =
            |listen: &str| daemon_base_url(&config_listening_on(listen), Some("token")).unwrap();
        // The loopback bind's own port, not the first listed one.
        assert_eq!(
            base("192.168.1.5:9000,127.0.0.1:8787"),
            "http://127.0.0.1:8787"
        );
        assert_eq!(base("[::1]:8790"), "http://[::1]:8790");
        assert_eq!(base("0.0.0.0:9000"), "http://127.0.0.1:9000");
    }

    #[test]
    fn the_cli_refuses_a_daemon_off_loopback() {
        for listen in ["192.168.1.5:9000", "[2001:db8::1]:9000", "127.0.0.2:8787"] {
            let config = config_listening_on(listen);
            let err = daemon_base_url(&config, Some("token")).unwrap_err();
            assert!(
                err.to_string().contains("no loopback address"),
                "{listen}: {err}"
            );
            // A call without the token may still reach it.
            assert!(daemon_base_url(&config, None).is_ok(), "{listen}");
        }
        assert_eq!(
            daemon_base_url(&config_listening_on("192.168.1.5:9000"), None).unwrap(),
            "http://192.168.1.5:9000"
        );
    }

    #[test]
    fn the_daemon_agent_does_not_follow_redirects() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        // The redirect target records whether anything connected to it.
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_addr = target.local_addr().unwrap();
        let daemon = TcpListener::bind("127.0.0.1:0").unwrap();
        let daemon_addr = daemon.local_addr().unwrap();
        let server = bookclerk_config::task::thread(move || {
            let (mut stream, _) = daemon.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).unwrap();
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/api/status\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(reply.as_bytes()).unwrap();
        });
        let result = get_json(&format!("http://{daemon_addr}/api/status"), None);
        server.join().unwrap();
        assert!(result.is_err(), "a redirect is not a JSON answer");
        assert!(
            target.accept().is_err(),
            "the redirect target must not be contacted"
        );
    }

    #[test]
    fn sign_in_url_is_loopback_code_query() {
        assert_eq!(
            sign_in_url("http://localhost:8787/", "abc"),
            "http://localhost:8787/api/auth/tray-handoff?code=abc"
        );
        assert!(!sign_in_url("http://localhost:8787", "abc").contains("token="));
    }

    #[test]
    fn parse_prepare_response_requires_code_and_ttl() {
        let (code, ttl) = parse_prepare_response(&serde_json::json!({
            "code": "deadbeef",
            "expires_in_secs": 180
        }))
        .unwrap();
        assert_eq!(code, "deadbeef");
        assert_eq!(ttl, 180);

        let (_, ttl) = parse_prepare_response(&serde_json::json!({ "code": "aa" })).unwrap();
        assert_eq!(ttl, 180);

        let (_, ttl) =
            parse_prepare_response(&serde_json::json!({ "code": "aa", "expires_in_secs": 10 }))
                .unwrap();
        assert_eq!(ttl, 30);

        assert!(parse_prepare_response(&serde_json::json!({ "code": "" })).is_err());
        assert!(parse_prepare_response(&serde_json::json!({})).is_err());
    }
}
