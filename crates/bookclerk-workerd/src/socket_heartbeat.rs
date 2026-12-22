//! The timer of one heartbeat the socket broker sends, without I/O.
//!
//! A guest asks for a heartbeat with `Sockets.setHeartbeat`: a frame, an
//! interval, the frames that acknowledge a beat and the frames by which the
//! server asks for one at once. [`Heartbeat`] decides when a beat is due and
//! when a missing acknowledgement means the connection is gone; the broker
//! (`socket_broker`) sleeps, writes and drops the connection. Times are
//! durations since any fixed moment the caller picks.
//!
//! The broker knows no protocol: what a beat looks like and what answers it
//! come from the guest.

use std::time::Duration;

use bookclerk_plugin_abi::sockets::matches_heartbeat_frame;
use bookclerk_plugin_abi::{SocketFrame, SocketHeartbeat};

/// What the broker does when it looks at a heartbeat's timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Beat {
    /// Nothing is due yet, or the socket has no heartbeat.
    Wait,
    /// Send this frame now.
    Send(SocketFrame),
    /// The last beat was never acknowledged: drop the connection.
    Lost,
}

/// What an incoming frame means to a heartbeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeatFrame {
    /// The server asks for a beat: send this frame at once.
    Requested(SocketFrame),
    /// The frame acknowledged a beat; the guest never sees it.
    Acknowledged,
    /// Nothing to do with the heartbeat.
    Other,
}

/// One socket's running heartbeat.
#[derive(Debug, Clone)]
pub struct Heartbeat {
    /// What the guest asked for; its interval is not zero.
    spec: SocketHeartbeat,
    /// When the next beat is due.
    due: Duration,
    /// Whether a timed beat went out that no frame has acknowledged.
    unacknowledged: bool,
    /// Whether the broker stopped reading at some point since the last
    /// beat, so an acknowledgement may be waiting unread and its absence
    /// proves nothing.
    unread: bool,
}

/// A heartbeat's interval.
fn interval(spec: &SocketHeartbeat) -> Duration {
    Duration::from_millis(u64::from(spec.interval_ms))
}

impl Heartbeat {
    /// Starts a heartbeat.
    ///
    /// # Arguments
    ///
    /// * `spec` - What the guest asked for, already checked.
    /// * `now` - The current time.
    /// * `draw` - Any random number; it places the first beat somewhere in
    ///   the first interval, so many sockets reconnecting together do not
    ///   beat together.
    ///
    /// # Returns
    ///
    /// The heartbeat, or `None` when the interval is zero.
    #[must_use]
    pub fn start(spec: SocketHeartbeat, now: Duration, draw: u32) -> Option<Self> {
        let offset = draw.checked_rem(spec.interval_ms)?;
        Some(Self {
            due: now + Duration::from_millis(u64::from(offset)),
            spec,
            unacknowledged: false,
            unread: false,
        })
    }

    /// Replaces what a running heartbeat sends and matches, keeping its
    /// timer. With other `acks`, the beat already sent is no longer judged:
    /// its answer may have come before they could match it.
    ///
    /// # Returns
    ///
    /// False, changing nothing, when `spec` has another interval and the
    /// heartbeat must start again.
    pub fn replace(&mut self, spec: SocketHeartbeat) -> bool {
        if spec.interval_ms != self.spec.interval_ms {
            return false;
        }
        if spec.acks != self.spec.acks {
            self.unacknowledged = false;
        }
        self.spec = spec;
        true
    }

    /// When the next beat is due.
    #[must_use]
    pub fn due(&self) -> Duration {
        self.due
    }

    /// Records that the broker is not reading the socket, or did not for a
    /// while.
    pub fn missed_reading(&mut self) {
        self.unread = true;
    }

    /// Takes what is due at `now`.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time.
    /// * `reading` - Whether the broker is reading the socket.
    pub fn beat(&mut self, now: Duration, reading: bool) -> Beat {
        if now < self.due {
            return Beat::Wait;
        }
        if self.unacknowledged && !self.unread && reading && !self.spec.acks.is_empty() {
            return Beat::Lost;
        }
        self.unacknowledged = true;
        self.unread = !reading;
        // Keep the cadence, but never send a burst to catch up.
        let next = self.due + interval(&self.spec);
        self.due = if next > now {
            next
        } else {
            now + interval(&self.spec)
        };
        Beat::Send(self.spec.frame.clone())
    }

    /// Reads one incoming frame.
    pub fn inbound(&mut self, frame: &SocketFrame) -> BeatFrame {
        let acknowledged = matches_heartbeat_frame(frame, &self.spec.acks);
        if acknowledged {
            self.unacknowledged = false;
        }
        if matches_heartbeat_frame(frame, &self.spec.requests) {
            return BeatFrame::Requested(self.spec.frame.clone());
        }
        if acknowledged {
            BeatFrame::Acknowledged
        } else {
            BeatFrame::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::SocketFrameMatch;

    /// A text frame.
    fn text(value: &str) -> SocketFrame {
        SocketFrame::Text(value.into())
    }

    /// A one-second heartbeat that expects `pong` and answers `now`.
    fn spec(frame: &str) -> SocketHeartbeat {
        SocketHeartbeat {
            frame: text(frame),
            interval_ms: 1_000,
            acks: vec![SocketFrameMatch::Exact(text("pong"))],
            requests: vec![SocketFrameMatch::Exact(text("now"))],
        }
    }

    /// A duration in milliseconds.
    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// A heartbeat started at 10 s whose first beat is due 250 ms later.
    #[allow(clippy::unwrap_used)]
    fn started() -> Heartbeat {
        Heartbeat::start(spec("a"), ms(10_000), 5_250).unwrap()
    }

    #[test]
    fn the_first_beat_is_inside_the_first_interval_then_each_interval() {
        let mut beat = started();
        assert_eq!(beat.beat(ms(10_249), true), Beat::Wait);
        assert_eq!(beat.beat(ms(10_250), true), Beat::Send(text("a")));
        assert_eq!(beat.inbound(&text("pong")), BeatFrame::Acknowledged);
        // A slightly late beat keeps the cadence.
        assert_eq!(beat.beat(ms(11_300), true), Beat::Send(text("a")));
        assert_eq!(beat.due(), ms(12_250));
        assert_eq!(beat.inbound(&text("pong")), BeatFrame::Acknowledged);
        // A very late one sends once, not once per missed interval.
        assert_eq!(beat.beat(ms(20_000), true), Beat::Send(text("a")));
        assert_eq!(beat.due(), ms(21_000));
        assert!(Heartbeat::start(SocketHeartbeat::default(), ms(0), 7).is_none());
    }

    #[test]
    fn a_missing_acknowledgement_loses_the_socket_at_the_next_beat() {
        let mut beat = started();
        assert_eq!(beat.beat(ms(10_250), true), Beat::Send(text("a")));
        assert_eq!(beat.inbound(&text("event")), BeatFrame::Other);
        assert_eq!(beat.beat(ms(11_249), true), Beat::Wait);
        assert_eq!(beat.beat(ms(11_250), true), Beat::Lost);
    }

    #[test]
    fn without_acks_nothing_is_lost() {
        let mut quiet = spec("a");
        quiet.acks.clear();
        let mut beat = started();
        assert!(beat.replace(quiet));
        for at in [10_250, 11_250, 12_250] {
            assert_eq!(beat.beat(ms(at), true), Beat::Send(text("a")));
        }
    }

    #[test]
    fn a_paused_reader_never_loses_the_socket() {
        let mut beat = started();
        assert_eq!(beat.beat(ms(10_250), true), Beat::Send(text("a")));
        beat.missed_reading();
        // Paused in between, though reading again now.
        assert_eq!(beat.beat(ms(11_250), true), Beat::Send(text("a")));
        // Not reading while the beat goes out.
        assert_eq!(beat.beat(ms(12_250), false), Beat::Send(text("a")));
        assert_eq!(beat.beat(ms(13_250), true), Beat::Send(text("a")));
        // A whole interval of reading without an answer.
        assert_eq!(beat.beat(ms(14_250), true), Beat::Lost);
    }

    #[test]
    fn a_request_is_answered_at_once_and_leaves_the_timer_alone() {
        let mut beat = started();
        assert_eq!(
            beat.inbound(&text("now")),
            BeatFrame::Requested(text("a")),
            "before the first beat"
        );
        assert_eq!(beat.due(), ms(10_250));
        // The answer to a request is not judged, so the next beat goes out.
        assert_eq!(beat.beat(ms(10_250), true), Beat::Send(text("a")));
    }

    #[test]
    fn a_beat_is_not_judged_by_acks_set_after_it() {
        let mut quiet = spec("a");
        quiet.acks.clear();
        let mut beat = started();
        assert!(beat.replace(quiet));
        assert_eq!(beat.beat(ms(10_250), true), Beat::Send(text("a")));
        // The answer reached the guest, which only now names it.
        assert_eq!(beat.inbound(&text("pong")), BeatFrame::Other);
        assert!(beat.replace(spec("a")));
        assert_eq!(beat.beat(ms(11_250), true), Beat::Send(text("a")));
        assert_eq!(beat.beat(ms(12_250), true), Beat::Lost);
    }

    #[test]
    fn replacing_the_frame_keeps_the_timer_and_the_open_question() {
        let mut beat = started();
        assert!(beat.replace(spec("b")));
        assert_eq!(beat.beat(ms(10_250), true), Beat::Send(text("b")));
        assert!(beat.replace(spec("c")));
        assert_eq!(beat.beat(ms(11_250), true), Beat::Lost);
        let mut slower = spec("d");
        slower.interval_ms = 2_000;
        assert!(!beat.replace(slower), "another interval starts again");
    }
}
