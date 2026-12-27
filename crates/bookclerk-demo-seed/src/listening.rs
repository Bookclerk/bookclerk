//! What Sam and the visitor listened to in the weeks before the demo.
//!
//! Stats, the patrons' board and the shelves are counted from what people
//! heard, and nobody listens in a demo: it has no audio files. So the seed
//! writes the listening an app would have reported ([`seed_listening`]):
//! sessions on most days up to yesterday, books finished on the day their
//! last session ended, and one book each is in the middle of. Three books
//! are on both lists, so the two have something in common to compare.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use bookclerk_library::{
    ChangeOrigin, EditionProgressEdit, LibraryStore, OfflineListening, OutsideSession, PlaybackMs,
    PositionCopy,
};
use chrono::{DateTime, Duration, NaiveTime, Utc};

use crate::{listing_marketplace, new_book, StoreRecords, LIBRARY, SAMPLE_LOGIN, VISITOR_LOGIN};

/// Who kept the seeded sessions ([`OutsideSession::source`]). With each
/// session's id it lets a resumed seed replace them rather than add to them.
const SOURCE: &str = "demo-seed";

/// How much of a book is heard on each of its days, relative to the others,
/// repeated when it took longer: people do not listen the same every day.
const DAY_WEIGHTS: [i64; 7] = [3, 2, 4, 1, 3, 5, 2];

/// The two sittings of a day: when each starts (UTC, a morning and an
/// evening in Europe and the Americas alike) and its percent of the day.
const SITTINGS: [(NaiveTime, i64); 2] = [(at(12), 35), (at(19), 65)];

/// Milliseconds in a minute.
const MINUTE_MS: i64 = 60_000;

/// The full hour `hour`, or midnight for an hour no clock has.
const fn at(hour: u32) -> NaiveTime {
    match NaiveTime::from_hms_opt(hour, 0, 0) {
        Some(time) => time,
        None => NaiveTime::MIN,
    }
}

/// One book somebody listened to.
struct Heard {
    /// The title, by its key in [`LIBRARY`].
    key: &'static str,
    /// How many days ago they started it.
    from: i64,
    /// On how many days in a row they listened to it.
    days: i64,
    /// How far they got, in percent; 100 finished it.
    percent: i64,
}

/// A book heard to its end, started `from` days ago over `days` days.
const fn finished(key: &'static str, from: i64, days: i64) -> Heard {
    Heard {
        key,
        from,
        days,
        percent: 100,
    }
}

/// What the visitor listened to, oldest first.
const VISITOR_HEARD: [Heard; 7] = [
    finished("demo-where-the-crawdads-sing", 72, 9),
    finished("demo-enders-game", 58, 8),
    finished("demo-the-midnight-library", 47, 7),
    finished("demo-the-martian", 37, 8),
    finished("demo-lessons-in-chemistry", 26, 8),
    finished("demo-the-silent-patient", 15, 6),
    Heard {
        key: "demo-project-hail-mary",
        from: 8,
        days: 8,
        percent: 62,
    },
];

/// What Sam listened to, oldest first.
const SAM_HEARD: [Heard; 8] = [
    finished("demo-dune", 75, 14),
    finished("demo-project-hail-mary", 58, 10),
    finished("demo-mistborn-1-part-1", 45, 5),
    finished("demo-mistborn-1-part-2", 39, 5),
    finished("demo-the-midnight-library", 31, 6),
    finished("demo-the-silent-patient", 22, 6),
    finished("demo-children-of-time", 14, 10),
    Heard {
        key: "demo-born-a-crime",
        from: 4,
        days: 4,
        percent: 55,
    },
];

/// One sitting with a book.
struct Session {
    /// When it began.
    start: DateTime<Utc>,
    /// How long it lasted, all of it listening, in milliseconds.
    listened_ms: i64,
}

/// The sittings in which `heard_ms` of a book was heard.
///
/// # Arguments
///
/// * `heard` - The book and the days it took.
/// * `heard_ms` - How much of it was heard in all, in milliseconds.
/// * `when` - The time the days count back from.
///
/// # Returns
///
/// The sittings, oldest first; their lengths add up to `heard_ms`.
fn sessions(heard: &Heard, heard_ms: i64, when: DateTime<Utc>) -> Vec<Session> {
    let weights: Vec<i64> = DAY_WEIGHTS
        .into_iter()
        .cycle()
        .take(usize::try_from(heard.days).unwrap_or(0))
        .collect();
    let whole: i64 = weights.iter().sum::<i64>() * 100;
    let mut out = Vec::with_capacity(weights.len() * SITTINGS.len());
    let (mut parts, mut told) = (0, 0);
    let mut days_ago = heard.from;
    for weight in weights {
        let day = (when - Duration::days(days_ago)).date_naive();
        for (time, percent) in SITTINGS {
            // Rounded on the running total, so nothing is lost on the way.
            parts += weight * percent;
            let until = heard_ms * parts / whole;
            out.push(Session {
                // Nobody presses play on the hour every day.
                start: day.and_time(time).and_utc() + Duration::minutes(days_ago * 7 % 40),
                listened_ms: until - told,
            });
            told = until;
        }
        days_ago -= 1;
    }
    out
}

/// Writes what Sam and the visitor listened to before the demo began: the
/// sessions Stats counts, where each stopped in the book they are in, and
/// the books they finished with the days they did.
///
/// Run it after [`crate::seed`] and [`crate::seed_visitor`]. A listener the
/// library does not have is left out, as is a book of a storefront missing
/// from `plugin_keys`. Running it again replaces what it wrote.
///
/// # Arguments
///
/// * `store` - The open library.
/// * `plugin_keys` - PluginKey of each enrolled storefront, by plugin id.
/// * `records` - The storefront records [`crate::seed`] was given.
/// * `when` - The time the library was seeded; the days count back from it.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn seed_listening(
    store: &LibraryStore,
    plugin_keys: &BTreeMap<&str, String>,
    records: &StoreRecords,
    when: DateTime<Utc>,
) -> Result<()> {
    let listeners: [(&str, &[Heard]); 2] =
        [(SAMPLE_LOGIN, &SAM_HEARD), (VISITOR_LOGIN, &VISITOR_HEARD)];
    for (login, books) in listeners {
        let Some(user) = store.get_user_by_login_name(login).await? else {
            continue;
        };
        for heard in books {
            listen(store, user.id, heard, plugin_keys, records, when)
                .await
                .with_context(|| format!("add the listening to {}", heard.key))?;
        }
    }
    Ok(())
}

/// Writes one listener's sessions with one book, then their place in it.
///
/// # Errors
///
/// Returns an error when a read or write fails.
async fn listen(
    store: &LibraryStore,
    user_id: i64,
    heard: &Heard,
    plugin_keys: &BTreeMap<&str, String>,
    records: &StoreRecords,
    when: DateTime<Utc>,
) -> Result<()> {
    let sample = LIBRARY
        .iter()
        .find(|sample| sample.product_id == heard.key)
        .with_context(|| format!("{} is not a title of the library", heard.key))?;
    let Some(plugin_key) = plugin_keys.get(sample.store.id) else {
        return Ok(());
    };
    let book = new_book(sample, records.get(sample.product_id));
    let edition = store
        .edition_of_listing(
            plugin_key,
            &listing_marketplace(&book.marketplace),
            &book.product_id,
        )
        .await?
        .context("the library does not list it")?;
    let work = store
        .work_of_edition(&edition)
        .await?
        .context("its edition has no work")?;
    let runtime_ms = book.length_minutes.unwrap_or(sample.minutes) * MINUTE_MS;
    let heard_ms = runtime_ms * heard.percent / 100;
    let sittings = sessions(heard, heard_ms, when);
    let named: Vec<(String, &Session)> = sittings
        .iter()
        .enumerate()
        .map(|(n, session)| (format!("{user_id}-{}-{n}", heard.key), session))
        .collect();
    let written: Vec<OutsideSession<'_>> = named
        .iter()
        .map(|(id, session)| OutsideSession {
            source: SOURCE,
            id,
            user_id,
            edition_id: &edition,
            started_at: Some(session.start),
            ended_at: ended(session),
            listened: PlaybackMs::from_stored(session.listened_ms),
        })
        .collect();
    store.record_outside_sessions(&written).await?;
    let (Some(first), Some(last)) = (sittings.first(), sittings.last()) else {
        return Ok(());
    };
    // The first sitting dates the start, the last one the finish.
    store
        .record_offline_listening(user_id, &work, offline(first))
        .await?;
    store
        .store_edition_progress(
            user_id,
            &edition,
            Some(&work),
            &EditionProgressEdit {
                position: Some(PlaybackMs::from_stored(heard_ms)),
                duration: Some(PlaybackMs::from_stored(runtime_ms)),
                finished: (heard.percent >= 100).then_some(true),
            },
            PositionCopy::AsStored,
            Some(offline(last)),
        )
        .await?;
    Ok(())
}

/// When a sitting ended.
fn ended(session: &Session) -> DateTime<Utc> {
    session.start + Duration::milliseconds(session.listened_ms)
}

/// A sitting as the library is told of listening it did not see: a history
/// brought in, which no store hears of. As the patron's own it would queue a
/// store sync for every book, on accounts that have no sign-in.
fn offline(session: &Session) -> OfflineListening {
    OfflineListening {
        at: ended(session),
        listened: PlaybackMs::from_stored(session.listened_ms),
        origin: ChangeOrigin::Import,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every listener's plan.
    fn plans() -> [&'static [Heard]; 2] {
        [&VISITOR_HEARD, &SAM_HEARD]
    }

    #[test]
    fn sittings_add_up_and_never_overlap() {
        let when = "2026-03-01T05:00:00Z".parse::<DateTime<Utc>>().unwrap();
        for plan in plans() {
            let mut before = DateTime::UNIX_EPOCH;
            for heard in plan {
                let sample = LIBRARY.iter().find(|s| s.product_id == heard.key).unwrap();
                let heard_ms = sample.minutes * MINUTE_MS * heard.percent / 100;
                let sittings = sessions(heard, heard_ms, when);
                assert_eq!(
                    sittings.iter().map(|s| s.listened_ms).sum::<i64>(),
                    heard_ms,
                    "{}",
                    heard.key
                );
                for sitting in &sittings {
                    assert!(before < sitting.start, "{} overlaps", heard.key);
                    before = ended(sitting);
                }
            }
            // The last one was yesterday, whatever the time of the bake.
            assert_eq!((when - Duration::days(1)).date_naive(), before.date_naive());
            assert!(before < when);
        }
    }

    #[test]
    fn nobody_starts_a_book_before_it_was_bought() {
        let when = Utc::now();
        for heard in plans().into_iter().flatten() {
            let place = LIBRARY
                .iter()
                .position(|s| s.product_id == heard.key)
                .unwrap();
            assert!(
                crate::bought_at(place, when) < when - Duration::days(heard.from),
                "{}",
                heard.key
            );
        }
    }
}
