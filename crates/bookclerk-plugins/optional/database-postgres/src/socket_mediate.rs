//! Guest-local Unix sockets that splice into the workerd TCP gateway.
//!
//! sqlx/SeaORM only dial TCP or `{dir}/.s.PGSQL.{port}`. When
//! [`bookclerk_plugin_sdk::SOCKET_PROXY_ENV`] is set, every engine connect
//! goes to a short Unix listener in this process; accept loops call
//! [`bookclerk_plugin_sdk::connect_socket`] so ambient `AF_INET` is unused.
//!
//! The splice moves bytes and nothing else: TLS runs between sqlx and the
//! server, end to end, as [`PgTransport`] settles it.

#![allow(clippy::missing_docs_in_private_items)]

use std::path::PathBuf;

use bookclerk_db_exec::pg_transport::PgTransport;
use sea_orm::DbErr;

#[cfg(unix)]
use std::collections::HashSet;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::sync::OnceLock;

/// Directory of the guest-local Unix socket that is spliced to `transport`'s
/// server through the Bookclerk socket proxy.
///
/// # Returns
///
/// `None` when `BOOKCLERK_SOCKET_PROXY` is unset (plugin crate unit tests)
/// and sqlx dials the server itself.
///
/// # Errors
///
/// Returns when nested Deny
/// ([`bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV`] is `1`) is set without
/// a proxy, the URL is not a TCP Postgres target, the local listener cannot
/// be bound, or the platform cannot mediate: sqlx has no Windows Unix-socket
/// path to splice through the named-pipe proxy.
pub async fn mediated_socket_dir(transport: &PgTransport) -> Result<Option<PathBuf>, DbErr> {
    if std::env::var_os(bookclerk_plugin_sdk::SOCKET_PROXY_ENV).is_none() {
        if bookclerk_plugin_sdk::nested_native_jail_requested() {
            return Err(DbErr::Custom(format!(
                "{} is required when {}=1; nested Deny forbids ambient TCP",
                bookclerk_plugin_sdk::SOCKET_PROXY_ENV,
                bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV,
            )));
        }
        return Ok(None);
    }
    #[cfg(not(unix))]
    {
        let _ = transport;
        Err(DbErr::Custom(
            "postgres guest cannot splice sqlx through SOCKET_PROXY on this platform; nested Deny forbids ambient TCP"
                .to_string(),
        ))
    }
    #[cfg(unix)]
    {
        let (host, port) = transport.target().ok_or_else(|| {
            DbErr::Custom(
                "postgres guest cannot dial a Unix-socket URL through the workerd socket proxy"
                    .into(),
            )
        })?;
        ensure_forwarder(host.to_string(), port)
            .await
            .map(|dir| Some(PathBuf::from(dir)))
    }
}

#[cfg(unix)]
struct Mediator {
    /// Directory fd path (`/proc/self/fd/N` on Linux) or short `/tmp` dir.
    sqlx_host: String,
    /// Keeps `/proc/self/fd/N` valid for sqlx `connect`.
    _dir_fd: std::fs::File,
    started: HashSet<(String, u16)>,
}

#[cfg(unix)]
fn mediator() -> &'static tokio::sync::Mutex<Option<Mediator>> {
    static CELL: OnceLock<tokio::sync::Mutex<Option<Mediator>>> = OnceLock::new();
    CELL.get_or_init(|| tokio::sync::Mutex::new(None))
}

#[cfg(unix)]
async fn ensure_forwarder(host: String, port: u16) -> Result<String, DbErr> {
    let mut slot = mediator().lock().await;
    if slot.is_none() {
        *slot = Some(open_mediator()?);
    }
    let med = slot
        .as_mut()
        .ok_or_else(|| DbErr::Custom("postgres socket mediator failed to initialize".into()))?;
    if med.started.insert((host.clone(), port)) {
        spawn_accept_loop(&med.sqlx_host, host, port)?;
    }
    Ok(med.sqlx_host.clone())
}

#[cfg(unix)]
fn open_mediator() -> Result<Mediator, DbErr> {
    let dir = mediator_dir()?;
    std::fs::create_dir_all(&dir).map_err(|err| {
        DbErr::Custom(format!(
            "postgres socket mediator mkdir {}: {err}",
            dir.display()
        ))
    })?;
    let dir_fd = std::fs::File::open(&dir).map_err(|err| {
        DbErr::Custom(format!(
            "postgres socket mediator open {}: {err}",
            dir.display()
        ))
    })?;
    let sqlx_host = sqlx_host_for(&dir, &dir_fd);
    Ok(Mediator {
        sqlx_host,
        _dir_fd: dir_fd,
        started: HashSet::new(),
    })
}

#[cfg(unix)]
fn mediator_dir() -> Result<PathBuf, DbErr> {
    #[cfg(target_os = "linux")]
    {
        let base = std::env::var_os("TMPDIR")
            .or_else(|| std::env::var_os("TMP"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Ok(base.join(format!("pg-uds-{}", std::process::id())))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let dir = std::env::var_os(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV).ok_or_else(|| {
            DbErr::Custom(format!(
                "{} is required for the macOS postgres mediator; /tmp is not a guest write",
                bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV
            ))
        })?;
        let dir = PathBuf::from(dir);
        let socket = dir.join(".s.PGSQL.65535");
        let len = socket.as_os_str().len();
        if len >= sun_path_capacity() {
            return Err(DbErr::Custom(format!(
                "postgres socket path length {len} does not fit sockaddr_un capacity {}; directory {} is too long",
                sun_path_capacity(),
                dir.display()
            )));
        }
        Ok(dir)
    }
}

#[cfg(unix)]
fn sqlx_host_for(dir: &Path, dir_fd: &std::fs::File) -> String {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let _ = dir;
        format!("/proc/self/fd/{}", dir_fd.as_raw_fd())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir_fd;
        dir.to_string_lossy().into_owned()
    }
}

#[cfg(unix)]
fn spawn_accept_loop(sqlx_host: &str, host: String, port: u16) -> Result<(), DbErr> {
    let name = format!(".s.PGSQL.{port}");
    let bind_path = PathBuf::from(sqlx_host).join(&name);
    let std_listener = bind_sqlx_socket(&bind_path).map_err(|err| {
        DbErr::Custom(format!(
            "postgres socket mediator bind {}: {err}",
            bind_path.display()
        ))
    })?;
    std_listener
        .set_nonblocking(true)
        .map_err(|err| DbErr::Custom(format!("postgres socket mediator nonblocking: {err}")))?;
    let listener = tokio::net::UnixListener::from_std(std_listener)
        .map_err(|err| DbErr::Custom(format!("postgres socket mediator tokio: {err}")))?;
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((local, _)) => {
                    let dest_host = host.clone();
                    tokio::spawn(async move {
                        if let Err(err) = splice_to_proxy(local, dest_host, port).await {
                            tracing::warn!(
                                error = %err,
                                "postgres socket mediator could not splice through the socket proxy"
                            );
                            eprintln!("postgres socket mediator: {err}");
                        }
                    });
                }
                Err(err) => {
                    tracing::debug!(error = %err, "postgres socket mediator accept failed");
                    break;
                }
            }
        }
    });
    Ok(())
}

#[cfg(unix)]
fn bind_sqlx_socket(path: &Path) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::net::UnixListener;
    let _ = std::fs::remove_file(path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match UnixListener::bind(path) {
        Ok(listener) => Ok(listener),
        Err(err)
            if err.kind() == std::io::ErrorKind::InvalidInput
                || path.as_os_str().len() >= sun_path_capacity() =>
        {
            bind_sqlx_socket_short(path)
        }
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
fn sun_path_capacity() -> usize {
    if cfg!(target_os = "macos") {
        104
    } else {
        108
    }
}

#[cfg(all(unix, target_os = "linux"))]
fn bind_sqlx_socket_short(path: &Path) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixListener;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unix socket path has no parent directory",
        )
    })?;
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unix socket path has no file name",
        )
    })?;
    std::fs::create_dir_all(parent)?;
    let dir = std::fs::File::open(parent)?;
    let proc_path = format!(
        "/proc/self/fd/{}/{}",
        dir.as_raw_fd(),
        Path::new(name).display()
    );
    let listener = UnixListener::bind(&proc_path)?;
    // `dir` must outlive bind only; the inode lives in `parent`. Keep the
    // mediator dir fd (separate File) for sqlx connect.
    drop(dir);
    Ok(listener)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn bind_sqlx_socket_short(path: &Path) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;
    static CHDIR_BIND: Mutex<()> = Mutex::new(());
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unix socket path has no parent directory",
        )
    })?;
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unix socket path has no file name",
        )
    })?;
    std::fs::create_dir_all(parent)?;
    let _guard = CHDIR_BIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cwd = std::env::current_dir()?;
    std::env::set_current_dir(parent)?;
    let result = UnixListener::bind(name);
    let restore = std::env::set_current_dir(&cwd);
    match (result, restore) {
        (Ok(listener), Ok(())) => Ok(listener),
        (Ok(_), Err(err)) => Err(err),
        (Err(err), _) => Err(err),
    }
}

#[cfg(unix)]
async fn splice_to_proxy(
    local: tokio::net::UnixStream,
    host: String,
    port: u16,
) -> Result<(), bookclerk_plugin_sdk::SdkError> {
    let remote = bookclerk_plugin_sdk::connect_socket(
        bookclerk_plugin_sdk::SocketAddress {
            hostname: host,
            port,
        },
        bookclerk_plugin_sdk::ConnectOptions::default(),
    )
    .await?;
    // `fd:` / `handle:` proxies are mux streams. `PluginSocket::into_split`
    // only accepts a pathname Unix socket and panics on a mux link, which
    // sqlx reports as "connection reset by peer".
    let mut remote = remote.into_stream();
    let mut local = local;
    // Passes each side's close on. Otherwise a client that gives up (a
    // refused certificate, a sign-in timeout) would leave its server
    // connection open until the server drops it.
    if let Err(err) = tokio::io::copy_bidirectional(&mut local, &mut remote).await {
        tracing::debug!(error = %err, "postgres socket mediator connection ended");
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::await_holding_lock)]
mod tests {
    use super::*;

    /// `SOCKET_PROXY_ENV` is process-wide; tests that read or mutate it must not overlap.
    static SOCKET_PROXY_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The transport of a loopback URL.
    fn local() -> PgTransport {
        PgTransport::from_url("postgres://postgres@localhost:5432/postgres").expect("url")
    }

    #[tokio::test]
    async fn mediate_is_noop_without_socket_proxy() {
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var_os(bookclerk_plugin_sdk::SOCKET_PROXY_ENV);
        let previous_jail = std::env::var_os(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV);
        std::env::remove_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV);
        std::env::remove_var(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV);
        let out = mediated_socket_dir(&local()).await.expect("noop");
        assert_eq!(out, None);
        match previous {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV),
        }
        match previous_jail {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV),
        }
    }

    #[tokio::test]
    async fn nested_jail_without_socket_proxy_fails_closed() {
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var_os(bookclerk_plugin_sdk::SOCKET_PROXY_ENV);
        let previous_jail = std::env::var_os(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV);
        std::env::remove_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV);
        std::env::set_var(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV, "1");
        let err = mediated_socket_dir(&local())
            .await
            .expect_err("nested Deny must not use ambient TCP");
        let msg = err.to_string();
        assert!(msg.contains("SOCKET_PROXY"), "{msg}");
        match previous {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV),
        }
        match previous_jail {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::NESTED_NATIVE_JAIL_ENV),
        }
    }

    #[cfg(not(unix))]
    #[tokio::test]
    async fn mediate_fails_closed_when_socket_proxy_is_set() {
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var_os(bookclerk_plugin_sdk::SOCKET_PROXY_ENV);
        std::env::set_var(
            bookclerk_plugin_sdk::SOCKET_PROXY_ENV,
            r"\\.\pipe\bc-s-test",
        );
        let err = mediated_socket_dir(&local())
            .await
            .expect_err("windows proxy must fail closed");
        let msg = err.to_string();
        assert!(
            msg.contains("cannot splice sqlx through SOCKET_PROXY"),
            "{msg}"
        );
        match previous {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mediator_splices_through_socket_proxy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Linux splices through `/proc/self/fd`. macOS binds in the guest IPC
        // directory, which has to fit `sockaddr_un`, so the fixture stays under
        // `/tmp` rather than a long `TMPDIR`.
        #[cfg(target_os = "linux")]
        let dir = std::env::temp_dir().join(format!(
            "pg-med-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        #[cfg(not(target_os = "linux"))]
        let dir = std::path::PathBuf::from(format!("/tmp/bc-med-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(not(target_os = "linux"))]
        let previous_ipc = {
            let previous = std::env::var_os(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV);
            std::env::set_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV, &dir);
            previous
        };
        let proxy_path = dir.join("proxy.sock");
        let listener = tokio::net::UnixListener::bind(&proxy_path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 256];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.contains("CONNECT localhost:5432"),
                "proxy request: {req}"
            );
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            stream.write_all(b"SQL").await.unwrap();
        });
        std::env::set_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV, &proxy_path);
        let sock_dir = mediated_socket_dir(&local())
            .await
            .expect("mediate")
            .expect("a socket directory");
        let sock_dir = sock_dir.to_str().expect("utf-8 path");
        assert!(
            sock_dir.starts_with('/'),
            "sqlx host must be a Unix directory: {sock_dir}"
        );
        let sock = format!("{sock_dir}/.s.PGSQL.5432");
        let mut client = tokio::net::UnixStream::connect(&sock)
            .await
            .unwrap_or_else(|err| panic!("connect {sock}: {err}"));
        let mut buf = [0_u8; 8];
        let n = client.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"SQL");
        server.await.unwrap();
        std::env::remove_var(bookclerk_plugin_sdk::SOCKET_PROXY_ENV);
        #[cfg(not(target_os = "linux"))]
        match previous_ipc {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `mediator_dir` is called directly so a prior splice cannot hide a missing env.
    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn mediator_dir_requires_guest_ipc_and_rejects_a_long_path() {
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var_os(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV);
        std::env::remove_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV);
        let missing = mediator_dir().expect_err("missing guest ipc dir");
        assert!(
            missing
                .to_string()
                .contains(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV),
            "{missing}"
        );

        let long = format!("/tmp/{}", "a".repeat(120));
        std::env::set_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV, &long);
        let err = mediator_dir().expect_err("long directory");
        let msg = err.to_string();
        assert!(msg.contains("too long"), "{msg}");
        assert!(msg.contains(&long), "{msg}");
        assert!(msg.contains(&sun_path_capacity().to_string()), "{msg}");

        match previous {
            Some(value) => std::env::set_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV, value),
            None => std::env::remove_var(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV),
        }
    }
}
