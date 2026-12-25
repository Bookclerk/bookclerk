//! `bookclerk libraries join --url <library>`: join with a sign-in at the
//! library (RFC 8252 for a native app: the authorization code comes back to
//! a loopback listener of this process).
//!
//! 1. Read the library's `GET /api/node/v1/info` under the transport
//!    policy; a self-signed library's fingerprint must be confirmed (typed
//!    `yes`, or `--fingerprint`).
//! 2. Listen on `127.0.0.1:<random port>`, print the authorize URL, and
//!    open a browser when one is present.
//! 3. Take the first `GET /join/callback` whose `state` matches, redeem the
//!    code with the PKCE verifier only this process holds, and record the
//!    link. A running daemon starts the link's client within a few seconds.
//!
//! With `--as shared-branch` the sign-in also offers to join as a shared branch (an owner
//! node that shares the library's database and DEK; only an empty install
//! may). When the library's Owner chooses shared branch, the sealed bootstrap is
//! opened with the node key and written as this install's own bootstrap
//! ([`bookclerk_node_client::apply_shared_branch_bootstrap`]); `bookclerkd` then
//! starts on it as a shared node at its next start.
//!
//! The verifier, `state`, code, node keys and bootstrap never go on argv or
//! into a log.

use std::time::{Duration, Instant};

use bookclerk_node_client::{
    apply_shared_branch_bootstrap, authorize_join, bootstrap_database_kind,
    database_guest_installed, inspect_library, install_problem, keep_brought_connections,
    redeem_branch_code, redeem_shared_branch_code, refuse_changed_library_key, AppliedSharedBranch,
    BranchRedeem, BroughtConnections, InspectedLibrary, JoinError,
};
use bookclerk_node_proto::{ConnectionType, JOIN_CALLBACK_PATH};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

/// How long the CLI waits for the browser to come back.
pub const CALLBACK_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Largest request head the loopback listener reads.
const MAX_CALLBACK_HEAD_BYTES: usize = 8 * 1024;

/// What the browser brought back.
#[derive(PartialEq, Eq)]
pub struct Callback {
    /// The authorization code.
    pub code: Zeroizing<String>,
    /// The library's `error`, when it denied.
    pub error: Option<String>,
    /// The connection type the library's user chose (`shared_branch`), when not a
    /// branch.
    pub connection: Option<String>,
}

impl std::fmt::Debug for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Callback")
            .field("error", &self.error)
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

/// Constant-time equality.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

/// The page the browser sees after the callback.
fn page(status: &str, text: &str) -> Vec<u8> {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Bookclerk</title>\
         <body style=\"font-family:sans-serif;margin:3rem\"><p>{text}</p></body>"
    );
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// Reads one request head from `stream` (bounded).
async fn read_head(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if buf.windows(4).any(|window| window == b"\r\n\r\n") {
            return String::from_utf8(buf).ok();
        }
        if buf.len() > MAX_CALLBACK_HEAD_BYTES {
            return None;
        }
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if read == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..read]);
    }
}

/// Waits on `listener` for `GET /join/callback?code=...&state=<state>`
/// until `deadline`. Requests for other paths, or with another `state`,
/// are answered and ignored.
///
/// # Errors
///
/// Returns an error when the deadline passes or the listener fails.
pub async fn wait_for_callback(
    listener: &TcpListener,
    state: &str,
    deadline: Instant,
) -> anyhow::Result<Callback> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            anyhow::bail!("the sign-in did not come back within 10 minutes; run join again");
        }
        let Ok(accepted) = tokio::time::timeout(remaining, listener.accept()).await else {
            anyhow::bail!("the sign-in did not come back within 10 minutes; run join again");
        };
        let (mut stream, _) = accepted?;
        let Some(head) = read_head(&mut stream).await else {
            continue;
        };
        let target = head
            .lines()
            .next()
            .and_then(|line| {
                let mut parts = line.split_whitespace();
                (parts.next() == Some("GET")).then(|| parts.next())?
            })
            .unwrap_or("");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != JOIN_CALLBACK_PATH {
            let _ = stream.write_all(&page("404 Not Found", "Not found.")).await;
            continue;
        }
        let mut code = None;
        let mut came_back = None;
        let mut error = None;
        let mut connection = None;
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match name.as_ref() {
                "code" => code = Some(Zeroizing::new(value.into_owned())),
                "state" => came_back = Some(value.into_owned()),
                "error" => error = Some(value.into_owned()),
                "connection" => connection = Some(value.into_owned()),
                _ => {}
            }
        }
        if !came_back.as_deref().is_some_and(|got| same(got, state)) {
            let _ = stream
                .write_all(&page(
                    "400 Bad Request",
                    "This sign-in is not the one the terminal is waiting for.",
                ))
                .await;
            continue;
        }
        let text = if error.is_some() {
            "The library did not let this branch join. You can close this tab."
        } else {
            "Signed in. Return to the terminal; you can close this tab."
        };
        let _ = stream.write_all(&page("200 OK", text)).await;
        let _ = stream.shutdown().await;
        return Ok(Callback {
            code: code.unwrap_or_default(),
            error,
            connection,
        });
    }
}

/// Opens `url` in a browser when this session has one. Best effort; the
/// URL is printed either way. It carries no secret (the PKCE challenge
/// and the `state`, which is useless without the verifier).
fn open_browser(url: &str) {
    if std::env::var_os("BOOKCLERK_NO_BROWSER").is_some() {
        return;
    }
    let spawned = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else if cfg!(windows) {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
    } else if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
    {
        std::process::Command::new("xdg-open").arg(url).spawn()
    } else {
        return;
    };
    if let Ok(mut child) = spawned {
        // Reap it in the background; its exit status does not matter.
        bookclerk_config::task::thread(move || {
            let _ = child.wait();
        });
    }
}

/// Asks the operator to confirm a self-signed library's fingerprint.
fn confirm_fingerprint(library: &InspectedLibrary, given: Option<&str>) -> anyhow::Result<()> {
    use std::io::{BufRead as _, IsTerminal as _};
    let Some(pin) = library.spki_pin.as_deref() else {
        return Ok(());
    };
    if let Some(given) = given {
        // Settings → Branches shows the fingerprint in spaced groups, with
        // or without its `sha256:` prefix.
        let given: String = given.chars().filter(|c| !c.is_whitespace()).collect();
        let given = match given.get(..7) {
            Some(prefix) if prefix.eq_ignore_ascii_case("sha256:") => &given[7..],
            _ => given.as_str(),
        };
        if same(given, pin) {
            return Ok(());
        }
        anyhow::bail!("the library's fingerprint is {pin}, not the one given; not joining");
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!(
            "{} uses a self-signed certificate with fingerprint {pin}; check it on the library's Settings → Branches page and pass --fingerprint",
            library.origin
        );
    }
    eprintln!(
        "{} uses a self-signed certificate.\nFingerprint: {pin}\n\
         Check that it matches the one on the library's Settings → Branches page.",
        library.origin
    );
    eprint!("Type yes if it matches: ");
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    if answer.trim().eq_ignore_ascii_case("yes") {
        Ok(())
    } else {
        anyhow::bail!("fingerprint not confirmed; not joining")
    }
}

/// How `libraries join --url` ended.
#[derive(Debug)]
pub enum Joined {
    /// A branch: the link is recorded and a running daemon dials it.
    Branch(bookclerk_control_plane::LibraryLink),
    /// A shared branch: the library's bootstrap is written; `bookclerkd` starts on
    /// it as a shared node at its next start.
    SharedBranch {
        /// The library id.
        library_id: String,
        /// The shared node id the library recorded.
        node_id: String,
        /// What was written.
        applied: AppliedSharedBranch,
    },
}

/// Refuses a shared branch join while `bookclerkd` runs on this install: applying
/// the bootstrap rewrites `config.toml` and `master.key` under it. Running
/// means this install's node (its `node-identity.json`) heartbeated within
/// the live window, the signal the library uses before removing an owner
/// node. An install whose daemon never ran has no identity file yet.
///
/// # Errors
///
/// Returns an error saying to stop `bookclerkd` while it runs, and the
/// read error.
async fn refuse_while_daemon_runs(
    store: &bookclerk_library::LibraryStore,
    config: &bookclerk_config::Config,
) -> anyhow::Result<()> {
    let files_dir = &config.paths().files_dir;
    if !bookclerk_control_plane::node_identity_path(files_dir).is_file() {
        return Ok(());
    }
    let node = bookclerk_control_plane::load_or_create_node_identity(files_dir)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    if bookclerk_control_plane::load_node_status(store, &node.node_id)
        .await?
        .is_some_and(|status| status.is_live(now_ms))
    {
        anyhow::bail!(
            "bookclerkd is running on this install (node {}): stop bookclerkd first, then join as a shared branch",
            node.node_id
        );
    }
    Ok(())
}

/// Runs `libraries join --url`, as a branch, or offering a shared branch when
/// `offer_shared_branch` (the library's Owner then chooses).
///
/// # Errors
///
/// Returns an error when the library cannot be read or refuses, the
/// fingerprint is not confirmed, the sign-in does not come back, a shared branch
/// join is not possible here, or the link or bootstrap cannot be written.
pub async fn join_with_sign_in(
    store: &bookclerk_library::LibraryStore,
    config: &bookclerk_config::Config,
    address: &str,
    branch_name: Option<&str>,
    fingerprint: Option<&str>,
    offer_shared_branch: bool,
) -> anyhow::Result<Joined> {
    if offer_shared_branch {
        if let Some(problem) = install_problem(store)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))?
        {
            anyhow::bail!("cannot join as a shared branch: {problem}");
        }
        refuse_while_daemon_runs(store, config).await?;
    }
    let library = inspect_library(address).await.map_err(|err| {
        anyhow::anyhow!(
            "could not read the library: {}",
            super::libraries::printable(&err.to_string())
        )
    })?;
    if !library.info.enrollment {
        anyhow::bail!("This library isn't accepting new branches");
    }
    confirm_fingerprint(&library, fingerprint)?;
    refuse_changed_library_key(store, &library.info.library_id, &library.info.library_key)
        .await
        .map_err(|err| anyhow::anyhow!("{err}; not joining"))?;
    eprintln!("Library key: {}", library.info.library_key);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}{JOIN_CALLBACK_PATH}");
    let branch_name = branch_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(default_branch_name, str::to_string);
    let authorization = authorize_join(&library, &redirect_uri, &branch_name, offer_shared_branch)
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    if offer_shared_branch {
        eprintln!(
            "Joining as a shared branch replaces this install's own (empty) library with {}'s.",
            library.info.library_name
        );
    }
    eprintln!(
        "Sign in to {} to let \"{branch_name}\" join it:\n\n  {}\n",
        super::libraries::printable(&library.info.library_name),
        authorization.authorize_url
    );
    open_browser(&authorization.authorize_url);
    eprintln!("Waiting for the sign-in (10 minutes)...");
    let callback = wait_for_callback(
        &listener,
        &authorization.state,
        Instant::now() + CALLBACK_TIMEOUT,
    )
    .await?;
    drop(listener);
    if callback.error.is_some() {
        anyhow::bail!("the library's user did not let this branch join");
    }
    if callback.code.is_empty() {
        anyhow::bail!("the sign-in came back without a code");
    }
    let connection = match callback.connection.as_deref() {
        None => ConnectionType::Branch,
        Some(raw) => ConnectionType::parse(raw)
            .ok_or_else(|| anyhow::anyhow!("the sign-in came back with an unknown connection"))?,
    };
    let redeem = BranchRedeem {
        origin: &library.origin,
        spki_pin: library.spki_pin.as_deref(),
        library_id: &library.info.library_id,
        library_key: library.info.library_key,
        code: &callback.code,
        verifier: &authorization.verifier,
        redirect_uri: &authorization.redirect_uri,
        branch_name: &branch_name,
        software_version: env!("CARGO_PKG_VERSION"),
        enrolled_node_id: None,
    };
    let keys = &authorization.keys;
    match connection {
        ConnectionType::Branch => {
            if offer_shared_branch {
                eprintln!("The library's user chose to let this install join as a branch.");
            }
            let redeem = &redeem;
            let redeemed = redeem_with_retries(|enrolled: Option<String>| async move {
                let retry = BranchRedeem {
                    enrolled_node_id: enrolled.as_deref(),
                    ..*redeem
                };
                redeem_branch_code(store, &retry, keys).await
            })
            .await
            .map_err(join_failed)?;
            // The CLI runs as the operator: the person is the install's only
            // Owner, as for the connections brought along.
            if let Some(person) =
                bookclerk_node_client::bind_join_person(store, None, &redeemed).await
            {
                retire_bound_patron_link(store, &redeemed.link.parent_library_id, person).await;
            }
            if let Some(bundle) = &redeemed.accounts {
                report_brought_connections(keep_brought_connections(store, None, bundle).await);
            }
            Ok(Joined::Branch(redeemed.link))
        }
        ConnectionType::SharedBranch => {
            if !offer_shared_branch {
                anyhow::bail!(
                    "the library answered for a shared branch join, which this join did not offer"
                );
            }
            if let Some(problem) = install_problem(store)
                .await
                .map_err(|err| anyhow::anyhow!("{err}"))?
            {
                anyhow::bail!("cannot join as a shared branch: {problem}");
            }
            let redeem = &redeem;
            let joined = redeem_with_retries(|_| redeem_shared_branch_code(redeem, keys))
                .await
                .map_err(join_failed)?;
            // The library holds the node now; the verifier lives only in
            // this process, so a failure from here names the node for the
            // operator to have removed there.
            let kind = bootstrap_database_kind(&joined.bootstrap.database);
            if !database_guest_installed(config, kind) {
                anyhow::bail!(
                    "the library's database is {}, and its database plugin is not installed here; install it (cargo stage-plugins --optional), ask the library's owner to remove node {}, and join again",
                    kind.as_str(),
                    joined.node_id
                );
            }
            // Checked again: a daemon started during the sign-in would run
            // on files rewritten under it.
            refuse_while_daemon_runs(store, config).await.map_err(|err| {
                anyhow::anyhow!(
                    "{err}; the library holds this install as node {}: ask its owner to remove it if you do not join again",
                    joined.node_id
                )
            })?;
            let password = config.auth_password().map(Zeroizing::new);
            let applied = apply_shared_branch_bootstrap(
                &config.paths().files_dir,
                &config.paths().config_file,
                &joined.bootstrap,
                password.as_ref().map(|p| p.as_str()),
            )
            // The library holds the node now: name it, so the operator can
            // have that shared branch removed there before joining again.
            .map_err(|err| {
                join_failed(JoinError::Unsaved {
                    node_id: Some(joined.node_id.clone()),
                    reason: err.to_string(),
                })
            })?;
            Ok(Joined::SharedBranch {
                library_id: joined.library_id,
                node_id: joined.node_id,
                applied,
            })
        }
    }
}

/// Tells the operator what became of the store connections the library's
/// user brought to this branch. The join stands either way.
fn report_brought_connections(kept: bookclerk_library::Result<BroughtConnections>) {
    eprintln!("{}", brought_connections_line(&kept));
}

/// The line [`report_brought_connections`] prints for `kept`.
fn brought_connections_line(kept: &bookclerk_library::Result<BroughtConnections>) -> String {
    match kept {
        Ok(BroughtConnections::Kept(report)) if report.refused_by_rule => {
            "Your store connections came with the join, but this install does not let you \
             connect store accounts; none were kept."
                .to_owned()
        }
        Ok(BroughtConnections::Kept(report)) => format!(
            "Store connections brought from the library: {} added, {} already here, {} \
             connected to someone else here (left as they are), {} not kept.",
            report.imported.len(),
            report.already_here.len(),
            report.taken.len(),
            report.failed.len()
        ),
        Ok(BroughtConnections::NoPerson(count)) => format!(
            "{count} store connection(s) came with the join, but this install has no single \
             Owner to keep them for; none were kept. Connect them in Accounts once you sign in."
        ),
        Err(err) => format!(
            "Store connections came with the join but could not be kept ({err}); connect them \
             in Accounts."
        ),
    }
}

/// Redeems a sign-in with `redeem`, again while it fails for a reason a
/// repeat of the same exchange can fix, up to [`REDEEM_ATTEMPTS`] times.
///
/// The verifier and keys live only in this process, so a lost answer or a
/// failed local write is retried here: the library answers a repeat of the
/// same exchange with the same node. A later attempt that fails differently
/// still reports the first save failure: it names the node the library
/// enrolled. Each retry after a save failure is given that node's id, for
/// [`BranchRedeem::enrolled_node_id`].
///
/// # Errors
///
/// Returns the first [`JoinError::SaveFailed`], else the last error.
async fn redeem_with_retries<T, F, Fut>(mut redeem: F) -> Result<T, JoinError>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<T, JoinError>>,
{
    let mut attempt = 1;
    let mut save_failed = None;
    let mut enrolled: Option<String> = None;
    loop {
        match redeem(enrolled.clone()).await {
            Err(err) if err.is_retryable() && attempt < REDEEM_ATTEMPTS => {
                if let JoinError::SaveFailed { node_id, .. } = &err {
                    enrolled.get_or_insert_with(|| node_id.clone());
                    save_failed.get_or_insert(err);
                }
                attempt += 1;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Ok(joined) => return Ok(joined),
            Err(err) => return Err(save_failed.unwrap_or(err)),
        }
    }
}

/// The error a failed join reports, with what to do about a node the
/// library enrolled but this install could not save.
fn join_failed(err: JoinError) -> anyhow::Error {
    let hint = if matches!(err, JoinError::SaveFailed { .. }) {
        "; ask the library's owner to remove that node, then join again"
    } else {
        ""
    };
    anyhow::anyhow!(
        "could not join the library: {}{hint}",
        super::libraries::printable(&err.to_string())
    )
}

/// How many times a join redeems its sign-in when the library's answer is
/// lost or the link it enrolled cannot be saved here.
const REDEEM_ATTEMPTS: u32 = 3;

/// This machine's name, as a default branch name.
fn default_branch_name() -> String {
    bookclerk_config::host_name()
        .map(|name| name.chars().take(64).collect::<String>())
        .filter(|name| bookclerk_node_proto::is_branch_name(name))
        .unwrap_or_else(|| "branch".into())
}

/// Signs out the patron link of the person the branch's own link now
/// binds: the branch link keeps their state in step, so the patron link
/// stops here at once, and its session at the library is ended too (when
/// the library answers within ten seconds; otherwise it idles out there,
/// or the patron revokes it).
async fn retire_bound_patron_link(
    store: &bookclerk_library::LibraryStore,
    library_id: &str,
    person: i64,
) {
    use bookclerk_control_plane::{
        load_library_link, load_patron_card, load_patron_link, sign_out_patron_link,
    };
    let link = match load_patron_link(store, library_id, person).await {
        Ok(Some(link)) if link.is_active() => link,
        Ok(_) => return,
        Err(err) => {
            tracing::warn!(%library_id, error = %err, "could not read the bound person's patron link");
            return;
        }
    };
    // Read before the sign-out deletes the token.
    let card = load_patron_card(store, &link).await.ok();
    let branch = load_library_link(store, library_id).await.ok().flatten();
    match sign_out_patron_link(store, library_id, person, &link.created_at).await {
        Ok(Some(_)) => {}
        // A newer link took its place: its token is not this one's to end.
        Ok(None) => return,
        Err(err) => {
            tracing::warn!(%library_id, error = %err, "could not sign out the bound person's patron link");
            return;
        }
    }
    if let (Some(card), Some(branch)) = (card, branch) {
        bookclerk_node_client::end_clerk_session(
            library_id,
            &branch.owner_origin,
            branch.spki_pin.as_deref(),
            &card,
        )
        .await;
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_brought_connections_line_says_what_was_kept() {
        use bookclerk_control_plane::CarriedImport;
        let key = || ("p".to_owned(), "a".to_owned());
        let kept = CarriedImport {
            imported: vec![key(), key()],
            already_here: vec![key()],
            unrecorded: Vec::new(),
            taken: Vec::new(),
            failed: vec![key()],
            refused_by_rule: false,
        };
        assert_eq!(
            brought_connections_line(&Ok(BroughtConnections::Kept(kept))),
            "Store connections brought from the library: 2 added, 1 already here, 0 connected \
             to someone else here (left as they are), 1 not kept."
        );
        let refused = CarriedImport {
            refused_by_rule: true,
            ..CarriedImport::default()
        };
        assert!(
            brought_connections_line(&Ok(BroughtConnections::Kept(refused)))
                .contains("does not let you connect store accounts")
        );
        assert!(
            brought_connections_line(&Ok(BroughtConnections::NoPerson(3)))
                .starts_with("3 store connection(s)")
        );
        let failed: bookclerk_library::Result<BroughtConnections> = Err(
            bookclerk_library::LibraryError::not_found(bookclerk_library::EntityKind::User, 1),
        );
        assert!(brought_connections_line(&failed).contains("could not be kept"));
        report_brought_connections(Ok(BroughtConnections::NoPerson(1)));
    }
    use super::*;

    async fn get(port: u16, target: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream
            .write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer).await;
        answer
    }

    #[tokio::test]
    async fn the_loopback_callback_takes_only_its_own_state() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = "s".repeat(43);
        let waiting = {
            let state = state.clone();
            bookclerk_config::task::spawn(async move {
                wait_for_callback(&listener, &state, Instant::now() + Duration::from_secs(20)).await
            })
        };
        // Another path, then another state, are answered and ignored.
        assert!(get(port, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        let wrong = get(port, "/join/callback?code=c1&state=nope").await;
        assert!(wrong.starts_with("HTTP/1.1 400"), "{wrong}");
        let ok = get(port, &format!("/join/callback?code=the-code&state={state}")).await;
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("Cache-Control: no-store"));
        assert!(!ok.contains("the-code"), "the code is not echoed");
        let callback = waiting.await.unwrap().unwrap();
        assert_eq!(callback.code.as_str(), "the-code");
        assert_eq!(callback.error, None);
        assert_eq!(callback.connection, None);
        assert!(!format!("{callback:?}").contains("the-code"));
    }

    #[tokio::test]
    async fn a_denied_sign_in_comes_back_as_an_error_and_the_wait_ends() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = bookclerk_config::task::spawn(async move {
            wait_for_callback(&listener, "abc", Instant::now() + Duration::from_secs(20)).await
        });
        get(port, "/join/callback?error=access_denied&state=abc").await;
        let callback = waiting.await.unwrap().unwrap();
        assert_eq!(callback.error.as_deref(), Some("access_denied"));
        assert!(callback.code.is_empty());

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let err = wait_for_callback(&listener, "abc", Instant::now())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("10 minutes"));
    }
}
