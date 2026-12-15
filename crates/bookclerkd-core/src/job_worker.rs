//! Small helpers the job and event workers share with feature modules.

use std::time::Duration;

/// Sleep `interval` with ±10% jitter (never negative).
pub fn jittered_delay(interval: Duration) -> Duration {
    let millis = interval.as_millis() as f64;
    let jitter = millis * 0.10;
    let offset = (rand::random::<f64>() * 2.0 - 1.0) * jitter;
    let adjusted = (millis + offset).max(0.0);
    Duration::from_millis(adjusted as u64)
}
