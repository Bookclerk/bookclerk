//! `bookclerk-text-vectors <model folder> <address>`: serves a text model's
//! vectors until it is told to stop. See the library's documentation.

use std::path::PathBuf;
use std::process::ExitCode;

use bookclerk_text_vectors::{routes, TextModel};

/// Waits until the process is told to stop. The first process of a container
/// gets no default signal handling: without this, stopping it would wait until
/// it is killed.
///
/// # Errors
///
/// When the signal cannot be listened for.
#[cfg(unix)]
async fn told_to_stop() -> std::io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    signal(SignalKind::terminate())?.recv().await;
    Ok(())
}

/// Waits until the process is told to stop.
///
/// # Errors
///
/// When the signal cannot be listened for.
#[cfg(not(unix))]
async fn told_to_stop() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}

/// Serves the model the arguments name.
///
/// # Errors
///
/// When the arguments are wrong, the model cannot be read or the address
/// cannot be listened on.
async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(folder), Some(address)) = (args.next(), args.next()) else {
        return Err("usage: bookclerk-text-vectors <model folder> <address>".into());
    };
    let address = address
        .into_string()
        .map_err(|_| "the address is no text")?;
    let model = TextModel::read(&PathBuf::from(folder))?;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let listener = tokio::net::TcpListener::bind(address).await?;
    println!("listening on {}", listener.local_addr()?);
    axum::serve(listener, routes(model, cores))
        .with_graceful_shutdown(async {
            if let Err(error) = told_to_stop().await {
                eprintln!("the signal to stop cannot be heard: {error}");
            }
        })
        .await?;
    Ok(())
}

/// Starts the server; a failure is printed and ends the process.
#[tokio::main]
async fn main() -> ExitCode {
    match serve().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
