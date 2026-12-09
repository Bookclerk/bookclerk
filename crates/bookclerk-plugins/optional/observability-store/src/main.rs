//! Serves the local observability store over the plugin protocol.

use bookclerk_plugin_observability_store::worker::StoreWorker;
use bookclerk_plugin_sdk::serve;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    serve(StoreWorker::default()).await?;
    Ok(())
}
