//! Head sampling: one keep-or-drop decision per trace.
//!
//! The decision is a pure function of the trace id, so every record of a
//! unit of work (its logs, its spans, the plugin calls and branch work that
//! continue its trace) gets the same answer on every node, with no state.
//! It reads the trace id's rightmost 56 bits, which W3C Trace Context
//! (level 2) makes random, the way the OpenTelemetry probability samplers
//! do.

/// Number of random bits read from a trace id.
const RANDOM_BITS: u32 = 56;

/// Whether a record of the trace `trace_id` is kept at `rate`.
///
/// A rate of 1 or more keeps everything and 0 or less (or not a number)
/// keeps nothing. A record outside any trace is kept with probability
/// `rate`, decided on its own.
///
/// # Arguments
///
/// * `trace_id` - The record's trace id, if it has one.
/// * `rate` - Share of traces kept, 0.0 to 1.0.
#[must_use]
pub fn keep(trace_id: Option<&[u8; 16]>, rate: f64) -> bool {
    if rate >= 1.0 {
        return true;
    }
    if rate.is_nan() || rate <= 0.0 {
        return false;
    }
    let randomness = match trace_id {
        Some(id) => {
            let mut bytes = [0u8; 8];
            bytes[1..].copy_from_slice(&id[9..]);
            u64::from_be_bytes(bytes)
        }
        None => rand::random::<u64>() >> (64 - RANDOM_BITS),
    };
    randomness < threshold(rate)
}

/// The 56-bit value below which a trace is kept at `rate` (0 < rate < 1).
fn threshold(rate: f64) -> u64 {
    let scale = f64::from(1u32 << 28) * f64::from(1u32 << 28);
    let scaled = (rate * scale).floor();
    // `scaled` lies in 0..2^56, which an f64 holds exactly and a u64
    // holds without truncation or sign loss.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = scaled as u64;
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trace id whose random part is `value`.
    fn id(value: u64) -> [u8; 16] {
        let mut id = [0xab; 16];
        id[8..].copy_from_slice(&value.to_be_bytes());
        id
    }

    #[test]
    fn the_extremes_keep_all_or_nothing() {
        assert!(keep(Some(&id(u64::MAX)), 1.0));
        assert!(!keep(Some(&id(0)), 0.0));
        assert!(!keep(None, f64::NAN));
    }

    #[test]
    fn the_decision_follows_the_random_bits_only() {
        let half = 1u64 << 55;
        assert!(keep(Some(&id(half - 1)), 0.5));
        assert!(!keep(Some(&id(half)), 0.5));
        // The byte above the 56 random bits does not matter.
        assert!(keep(Some(&id((0xff << 56) | 1)), 0.5));
    }

    #[test]
    fn about_the_rate_is_kept() {
        let kept = (0..10_000u64)
            .filter(|n| keep(Some(&id(n.wrapping_mul(0x9E37_79B9_7F4A_7C15))), 0.1))
            .count();
        assert!((800..1200).contains(&kept), "{kept}");
    }

    #[test]
    fn a_record_without_a_trace_is_sampled_at_random() {
        let kept = (0..2000).filter(|_| keep(None, 0.5)).count();
        assert!((600..1400).contains(&kept), "{kept}");
    }
}
