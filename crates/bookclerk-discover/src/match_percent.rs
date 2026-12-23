//! The one scale a book's match with a person's taste is shown on.
//!
//! A book's fit to a taste ([`crate::BookFit::aggregate`]) is the number
//! shelves are ranked by. It is a good order and a poor figure to show: a
//! book as close to an interest as that interest's own books are to each
//! other rarely passes 0.8, because an interest's pull is held under 1
//! until its books weigh as much as the person's heaviest interest. Read
//! as a percent it would tell someone their favourite books are a middling
//! match.
//!
//! [`match_percent`] stretches the fit over four fixed points, measured on
//! a library of 1,750 works whose owner holds 363 of them. At a fit of 0.7
//! and above (shown as 80% and up) lie 44% of the person's own books, each
//! measured without itself, and 14% of the others; at 0.5 and above (60%
//! and up) 70% of their own and 40% of the others. Between the points the
//! scale is straight, so it never changes the order: a book shown a higher
//! percent has the higher fit. See `docs/internals/discovery.md`, *The
//! taste match*.

use bookclerk_library::MatchPercent;

/// The scale's fixed points, lowest first: a fit and the percent it is
/// shown as.
const POINTS: [(f32, f32); 4] = [(0.0, 0.0), (0.5, 60.0), (0.7, 80.0), (1.0, 100.0)];

/// The percent a fit is shown as.
///
/// A fit past 1 (an interest the person asked for more of) is still 100%.
///
/// # Arguments
///
/// * `fit` - A book's fit to the taste as a whole
///   ([`crate::BookFit::aggregate`]).
///
/// # Returns
///
/// The nearest whole percent; 0 for a fit that is not a number.
#[must_use]
pub fn match_percent(fit: f32) -> MatchPercent {
    let percent = POINTS
        .windows(2)
        .find_map(|pair| {
            let [(low, from), (high, to)] = pair else {
                return None;
            };
            (fit > *low && fit <= *high).then(|| from + (fit - low) / (high - low) * (to - from))
        })
        .unwrap_or(if fit > 1.0 { 100.0 } else { 0.0 });
    MatchPercent::nearest(percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_holds_its_points_and_never_changes_the_order() {
        for (fit, percent) in [
            (-0.2, 0),
            (0.0, 0),
            (0.25, 30),
            (0.5, 60),
            (0.6, 70),
            (0.7, 80),
            (0.85, 90),
            (1.0, 100),
            (1.5, 100),
            (f32::INFINITY, 100),
            (f32::NAN, 0),
        ] {
            assert_eq!(match_percent(fit).get(), percent, "{fit}");
        }
        let mut last = 0;
        for step in 0..=1500_u16 {
            let percent = match_percent(f32::from(step) / 1000.0).get();
            assert!(percent >= last, "{step}");
            last = percent;
        }
    }
}
