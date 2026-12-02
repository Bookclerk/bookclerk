//! Replay conditional delete requests against a real local RPC server.
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use bookclerk_plugin_abi::{
    plugin_capnp::{destination, empty_reply},
    ByteRange, CopyResult, Destination, DestinationServer, ListOptions, ListPage, ObjectMetadata,
    PluginError, PutResult, ReadResult, Result, WriteOptions,
};
use tokio::io::AsyncRead;

/// Records the exact values delivered to the provider without touching storage.
#[derive(Default)]
struct RecordingDestination {
    /// One entry for each conditional deletion delegated by the RPC server.
    calls: Mutex<Vec<(String, String)>>,
}

#[async_trait::async_trait(?Send)]
impl Destination for RecordingDestination {
    async fn head(&self, _: &str) -> Result<Option<ObjectMetadata>> {
        unreachable!()
    }
    async fn list(&self, _: ListOptions) -> Result<ListPage> {
        unreachable!()
    }
    async fn get(&self, _: &str, _: Option<ByteRange>) -> Result<ReadResult> {
        unreachable!()
    }
    async fn put(
        &self,
        _: &str,
        _: Pin<Box<dyn AsyncRead + Send>>,
        _: WriteOptions,
    ) -> Result<PutResult> {
        unreachable!()
    }
    async fn copy(&self, _: &str, _: &str) -> Result<CopyResult> {
        unreachable!()
    }
    async fn delete(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn delete_if_match(&self, key: &str, etag: &str) -> Result<()> {
        self.calls
            .lock()
            .map_err(|_| PluginError::internal("recording destination mutex poisoned"))?
            .push((key.to_owned(), etag.to_owned()));
        Ok(())
    }
}

/// Send each seeded request through the same decoder and delegate as a guest.
#[tokio::test(flavor = "current_thread")]
async fn fuzz_corpus_delete_if_match_delivers_only_valid_exact_fields() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let recorder = Arc::new(RecordingDestination::default());
            let rpc: destination::Client =
                capnp_rpc::new_client(DestinationServer::new(recorder.clone(), 32));
            for path in super::corpus_files("delete_if_match") {
                let bytes = std::fs::read(&path).expect("deleteIfMatch seed");
                let accepted = path
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("accepted-");
                assert_eq!(
                    super::delete_if_match_oracle::check(&bytes),
                    accepted,
                    "{}",
                    path.display()
                );
                let message = super::delete_if_match_oracle::wire(&bytes).expect("seed frame");
                let params = message
                    .get_root::<destination::delete_if_match_params::Reader<'_>>()
                    .expect("seed parameters");
                let mut request = rpc.delete_if_match_request();
                request.set(params).expect("copy seed into RPC request");
                let reply = request.send().promise.await.expect("RPC reply");
                let response = reply.get().unwrap().get_result().unwrap().which().unwrap();
                if accepted {
                    assert!(matches!(response, empty_reply::Ok(())));
                    assert_eq!(
                        recorder.calls.lock().unwrap().as_slice(),
                        &[(
                            params.get_key().unwrap().to_string().unwrap(),
                            params.get_etag().unwrap().to_string().unwrap(),
                        )]
                    );
                } else {
                    let empty_reply::Err(err) = response else {
                        panic!("{} was accepted", path.display())
                    };
                    assert_eq!(
                        err.unwrap().get_code().unwrap().to_str().unwrap(),
                        "invalid_params"
                    );
                    assert!(
                        recorder.calls.lock().unwrap().is_empty(),
                        "{}",
                        path.display()
                    );
                }
                recorder.calls.lock().unwrap().clear();
            }
        })
        .await;
}
