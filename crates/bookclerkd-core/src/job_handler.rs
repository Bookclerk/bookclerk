//! The job context a handler runs under ([`JobExecCtx`]): its fence and
//! cooperative cancel token, and the versioned command ([`JobCommand`]) a
//! [`JobTransport`] runs. The in-process transport that dispatches to the
//! handlers stays in the daemon.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bookclerk_library::{JobFence, JobKind, JobPayload, JobRecord, JOB_PAYLOAD_VERSION};
use bookclerk_plugin_host::JobCheckpoint;
use chrono::{DateTime, Utc};

/// Fence + cooperative cancel token handed to a handler.
#[derive(Clone)]
pub struct JobExecCtx {
    /// Lease identity the handler must use for progress and finalization.
    pub fence: JobFence,
    /// Set when the heartbeat loses the fence or the operator cancels.
    pub cancel: Arc<AtomicBool>,
    /// 1-based attempt counter from the claim that produced this fence.
    pub attempt_count: i64,
    /// Durable dedup key; stable across reclaim of the same command.
    pub dedup_key: String,
    /// Lease expiry; used as the guest `deadlineUnixMs` hint.
    pub lease_expires_at: Option<DateTime<Utc>>,
    /// Checkpoint restored after a prior suspension, when present.
    pub checkpoint: Option<JobCheckpoint>,
    /// Resume ordinal from the durable payload; distinct from [`Self::attempt_count`].
    pub invocation_sequence: u32,
    /// Set when this daemon runs the job as a branch node for an owner
    /// library: the secrets the owner handed with it (opened with this
    /// node's box key, never written to disk) and token write-back under
    /// the owner's fence. `None` for the daemon's own jobs.
    pub host: Option<Arc<bookclerk_node_client::HostJobCtx>>,
    /// Set with [`Self::host`]: what the owner plugin's guest is opened
    /// with on this host (`CONFIG`, `SECRETS` under the consented grant,
    /// and the job's store credentials).
    pub host_bindings: Option<Arc<crate::library_link::remote_bindings::HostJobBindings>>,
}

impl JobExecCtx {
    /// True when the handler should stop after the current step.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Marks the handler cancelled (heartbeat loss or operator request).
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// Current command envelope version the daemon's job transports accept.
pub const JOB_COMMAND_VERSION: u32 = JOB_PAYLOAD_VERSION;

/// Versioned command decoded from a durable job row.
pub struct JobCommand {
    /// Envelope version (`JobPayload.v`).
    pub version: u32,
    /// Command kind.
    pub kind: JobKind,
    /// Kind-specific filters.
    pub payload: JobPayload,
}

impl JobCommand {
    /// Builds a command from a claimed row, rejecting unknown/invalid kinds.
    ///
    /// # Errors
    ///
    /// Returns an error when the envelope version or kind cannot be executed.
    pub fn from_record(job: &JobRecord) -> anyhow::Result<Self> {
        Self::from_parts(job.kind, job.payload.clone())
    }

    /// Builds a command from a kind and payload (a job handed by an owner
    /// library), rejecting unknown/invalid kinds.
    ///
    /// # Errors
    ///
    /// Returns an error when the envelope version or kind cannot be executed.
    pub fn from_parts(kind: JobKind, payload: JobPayload) -> anyhow::Result<Self> {
        if kind == JobKind::Invalid {
            anyhow::bail!("invalid_job");
        }
        if payload.v != JOB_COMMAND_VERSION {
            anyhow::bail!(
                "unsupported job command version {} (expected {JOB_COMMAND_VERSION})",
                payload.v
            );
        }
        Ok(Self {
            version: payload.v,
            kind,
            payload,
        })
    }
}

/// Executes a validated [`JobCommand`].
pub trait JobTransport: Send + Sync {
    /// Runs `cmd` until it finishes or `ctx` is cancelled.
    fn execute(
        &self,
        cmd: JobCommand,
        ctx: JobExecCtx,
    ) -> impl std::future::Future<Output = anyhow::Result<String>> + Send;
}
