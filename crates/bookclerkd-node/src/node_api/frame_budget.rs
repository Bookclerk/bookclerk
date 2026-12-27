//! How fast one connection may ask: a token bucket in front of a socket's
//! frames.
//!
//! The node socket and the clerk socket answer a connection's frames one at
//! a time, and each answer reads the library's database. Without a limit
//! one connection could keep it busy as fast as it answers. A
//! [`FrameBudget`] lets a burst through at once and then takes frames at a
//! steady rate. A connection over its budget is slowed down, never refused:
//! its next frame waits unread, so a peer that keeps sending fills its own
//! connection's buffers and no work is lost.

use std::time::Duration;

use futures::{Stream, StreamExt as _};
use tokio::time::Instant;

/// How fast one connection's frames are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameRate {
    /// Frames taken at once after a quiet spell. At least 1.
    burst: u32,
    /// Time in which one more frame is earned.
    every: Duration,
}

/// A branch's node socket: a burst of 400 frames, then 50 a second. A first
/// catalog sync sends 100 titles a frame, so even a library of 100,000
/// books is 1,000 frames and waits about 12 seconds in all.
pub(crate) const NODE_FRAMES: FrameRate = FrameRate {
    burst: 400,
    every: Duration::from_millis(20),
};

/// A clerk socket or patron link: a burst of 100 frames, then 10 a second,
/// for one person's own pages, copies and state.
pub(crate) const CLERK_FRAMES: FrameRate = FrameRate {
    burst: 100,
    every: Duration::from_millis(100),
};

/// What one connection may still ask right now.
///
/// Kept as the time at which the bucket is full again, so nothing has to
/// run while the connection is quiet.
#[derive(Debug)]
pub(crate) struct FrameBudget {
    /// The connection's rate.
    rate: FrameRate,
    /// When every frame taken so far has been earned back.
    full_at: Instant,
}

impl FrameBudget {
    /// A full budget at `rate`.
    pub(crate) fn new(rate: FrameRate) -> Self {
        Self {
            rate,
            full_at: Instant::now(),
        }
    }

    /// The earliest time the next frame may be taken; past or present while
    /// some of the burst is left.
    fn next_at(&self) -> Instant {
        let held = self.rate.every * self.rate.burst.saturating_sub(1);
        self.full_at.checked_sub(held).unwrap_or(self.full_at)
    }

    /// Records one taken frame.
    fn take(&mut self) {
        self.full_at = self.full_at.max(Instant::now()) + self.rate.every;
    }

    /// The next message of `stream`, once the budget allows one.
    ///
    /// Safe to drop before it finishes (a `select!` branch): no message is
    /// lost and nothing is charged until one arrives. Every message is
    /// charged, pings and pongs included.
    ///
    /// # Arguments
    ///
    /// * `stream` - The socket's receiving half.
    ///
    /// # Returns
    ///
    /// The message, or `None` when the stream ended.
    pub(crate) async fn next<S>(&mut self, stream: &mut S) -> Option<S::Item>
    where
        S: Stream + Unpin,
    {
        let at = self.next_at();
        if at > Instant::now() {
            tokio::time::sleep_until(at).await;
        }
        let message = stream.next().await?;
        self.take();
        Some(message)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{FrameBudget, FrameRate};

    /// Three at once, then one a second.
    const RATE: FrameRate = FrameRate {
        burst: 3,
        every: Duration::from_secs(1),
    };

    #[tokio::test(start_paused = true)]
    async fn a_burst_passes_at_once_and_the_rest_at_the_steady_rate() {
        let mut frames = futures::stream::iter(0..6);
        let mut budget = FrameBudget::new(RATE);
        let start = Instant::now();
        let mut taken = Vec::new();
        while let Some(frame) = budget.next(&mut frames).await {
            taken.push((frame, start.elapsed().as_secs()));
        }
        assert_eq!(taken, [(0, 0), (1, 0), (2, 0), (3, 1), (4, 2), (5, 3)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_spell_earns_the_burst_back_and_no_more() {
        let mut frames = futures::stream::iter(0..);
        let mut budget = FrameBudget::new(RATE);
        for _ in 0..3 {
            budget.next(&mut frames).await;
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
        let start = Instant::now();
        for _ in 0..3 {
            budget.next(&mut frames).await;
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        budget.next(&mut frames).await;
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_can_be_abandoned_without_losing_or_charging_a_frame() {
        let mut frames = futures::stream::iter(0..);
        let mut budget = FrameBudget::new(RATE);
        for _ in 0..3 {
            budget.next(&mut frames).await;
        }
        for _ in 0..4 {
            let early = Duration::from_millis(200);
            assert!(tokio::time::timeout(early, budget.next(&mut frames))
                .await
                .is_err());
        }
        assert_eq!(budget.next(&mut frames).await, Some(3));
    }
}
