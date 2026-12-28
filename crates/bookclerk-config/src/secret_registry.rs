//! The process-wide registry of secret values that logs must never show.
//!
//! [`crate::redact`] asks it which byte ranges of a text are secret. Each
//! value is held under one or more claims, and leaves the registry when the
//! last claim ends, so a daemon that runs for months does not keep every
//! token it ever saw:
//!
//! - **permanent**: configuration and process credentials, until
//!   [`unregister_secret`].
//! - **temporary**: one-time codes, handed credentials and other values with
//!   no owner here, for a bounded time and within a bounded budget.
//! - **held**: a value somebody typed, while a [`SecretHold`] lives.
//! - **sealed**: the plaintext of one sealed row, replaced when the row's
//!   plaintext changes and released when the row is deleted.
//!
//! Every value is matched in its encoded forms too (see [`encoded_forms`]).
//! A lookup reads the text once, whatever the number of values: each
//! position's first [`MIN_SECRET_LEN`] bytes select the few forms that could
//! start there.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher as _};
use std::ops::Range;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use crate::redact::is_sensitive_field;

/// Shortest value the registry takes, in bytes: scrubbing anything shorter
/// would blank ordinary words.
pub(crate) const MIN_SECRET_LEN: usize = 6;

/// How long a temporary value stays registered: as long as the longest
/// lived link or code a person is sent.
const TEMPORARY_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How much of [`TEMPORARY_LIFE`] may be gone before registering a value
/// again renews its claim.
const TEMPORARY_SLACK: Duration = Duration::from_secs(60 * 60);

/// How long a typed value stays registered after its [`SecretHold`] ends,
/// for lines a plugin wrote during the attempt that arrive late.
const HOLD_LINGER: Duration = Duration::from_secs(60);

/// How long a sealed row's earlier plaintext stays registered once it is
/// replaced or deleted: a call already running may still quote it.
const SEALED_LINGER: Duration = Duration::from_secs(60 * 60);

/// How many plaintexts of one sealed row stay registered: the current one
/// and the one before it, which a write that failed leaves in the database.
const SEALED_GENERATIONS: usize = 2;

/// Most sealed rows whose plaintext stays registered; the one registered
/// longest ago goes first, and is registered again when next unsealed. Rows
/// a batch statement deletes leave this way.
const MAX_SEALED_ROWS: usize = 10_000;

/// Most temporary values kept at once; the one closest to its end goes first.
const MAX_TEMPORARY: usize = 4096;

/// Most bytes all temporary values take together, before encoding.
const MAX_TEMPORARY_BYTES: usize = 1024 * 1024;

/// Shortest base64 fragment worth matching: fewer characters would match
/// unrelated text by chance.
const MIN_BASE64_FORM: usize = 8;

/// Shortest line of a multi-line value that is matched on its own.
const MIN_SECRET_LINE: usize = 20;

/// Words of the bitmap that says which two-byte starts any form has.
const START_WORDS: usize = 1024;

/// One encoded form and how many registered values produce it.
struct Form {
    /// The text to match.
    text: Box<str>,
    /// Registered values this is a form of.
    users: u32,
}

/// Finds registered forms in a text in one pass.
struct FormIndex {
    /// Forms by their first [`MIN_SECRET_LEN`] bytes.
    by_start: HashMap<[u8; MIN_SECRET_LEN], Vec<Form>>,
    /// One bit per two-byte start of a form, to skip most positions without
    /// a map lookup. A removed form's bit stays until the index is empty.
    starts: Vec<u64>,
}

impl FormIndex {
    /// An index that matches nothing.
    fn new() -> Self {
        Self {
            by_start: HashMap::new(),
            starts: vec![0; START_WORDS],
        }
    }

    /// The bitmap word and bit of a two-byte start.
    fn start_bit(first: u8, second: u8) -> (usize, u64) {
        let start = u16::from_be_bytes([first, second]);
        (usize::from(start >> 6), 1 << (start & 63))
    }

    /// Adds one use of `text`, which must be at least [`MIN_SECRET_LEN`]
    /// bytes; a shorter one is ignored.
    fn insert(&mut self, text: String) {
        let Some(start) = text.as_bytes().first_chunk::<MIN_SECRET_LEN>().copied() else {
            return;
        };
        let (word, bit) = Self::start_bit(start[0], start[1]);
        self.starts[word] |= bit;
        let forms = self.by_start.entry(start).or_default();
        match forms.iter_mut().find(|form| *form.text == *text) {
            Some(form) => form.users = form.users.saturating_add(1),
            None => forms.push(Form {
                text: text.into_boxed_str(),
                users: 1,
            }),
        }
    }

    /// Drops one use of `text`, and the form with its last use.
    fn remove(&mut self, text: &str) {
        let Some(start) = text.as_bytes().first_chunk::<MIN_SECRET_LEN>() else {
            return;
        };
        let Some(forms) = self.by_start.get_mut(start) else {
            return;
        };
        if let Some(form) = forms.iter_mut().find(|form| *form.text == *text) {
            form.users = form.users.saturating_sub(1);
        }
        forms.retain(|form| form.users > 0);
        if forms.is_empty() {
            self.by_start.remove(start);
        }
        if self.by_start.is_empty() {
            self.starts.fill(0);
        }
    }

    /// The end of the longest form that starts at `at` in `text`.
    fn longest_at(&self, text: &[u8], at: usize) -> Option<usize> {
        let rest = &text[at..];
        let start = rest.first_chunk::<MIN_SECRET_LEN>()?;
        let (word, bit) = Self::start_bit(start[0], start[1]);
        if self.starts[word] & bit == 0 {
            return None;
        }
        self.by_start
            .get(start)?
            .iter()
            .filter(|form| rest.starts_with(form.text.as_bytes()))
            .map(|form| at + form.text.len())
            .max()
    }

    /// The ranges of `text` that registered forms cover, in order;
    /// overlapping matches are one range, so no part of either is left.
    fn matches(&self, text: &str) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = Vec::new();
        if self.by_start.is_empty() {
            return found;
        }
        let bytes = text.as_bytes();
        for at in 0..bytes.len() {
            let Some(end) = self.longest_at(bytes, at) else {
                continue;
            };
            match found.last_mut() {
                Some(last) if at < last.end => last.end = last.end.max(end),
                _ => found.push(at..end),
            }
        }
        found
    }

    /// Whether any registered form appears in `text`.
    fn any(&self, text: &str) -> bool {
        let bytes = text.as_bytes();
        !self.by_start.is_empty() && (0..bytes.len()).any(|at| self.longest_at(bytes, at).is_some())
    }
}

/// Why one value is registered; it leaves when no claim is left.
#[derive(Default)]
struct Claims {
    /// Registered for the life of the process.
    permanent: bool,
    /// Live [`SecretHold`]s and sealed plaintexts that carry the value.
    holders: u32,
    /// When the temporary claim ends, while there is one.
    until: Option<Instant>,
}

impl Claims {
    /// Whether nothing keeps the value registered.
    fn is_empty(&self) -> bool {
        !self.permanent && self.holders == 0 && self.until.is_none()
    }
}

/// One plaintext a sealed row had.
struct Generation {
    /// Hash of the plaintext, to notice an unchanged one cheaply.
    fingerprint: u64,
    /// The values it registered.
    values: Vec<Arc<str>>,
}

/// The plaintexts of one sealed row that are still registered.
#[derive(Default)]
struct SealedRow {
    /// The registry's count when the newest one was registered.
    order: u64,
    /// The plaintexts, oldest first.
    generations: VecDeque<Generation>,
}

/// Every registered value, its claims, and the index that finds them.
struct Registry {
    /// Encoded forms of every registered value.
    index: FormIndex,
    /// Claims by value.
    values: HashMap<Arc<str>, Claims>,
    /// Plaintexts by sealed row.
    sealed: HashMap<String, SealedRow>,
    /// Counts registered plaintexts, to order rows by age.
    sealed_count: u64,
    /// Values with a temporary claim.
    temporary: usize,
    /// Bytes of those values.
    temporary_bytes: usize,
    /// No temporary claim ends before this; `None` when there is none.
    next_end: Option<Instant>,
}

impl Registry {
    /// A registry with no values.
    fn new() -> Self {
        Self {
            index: FormIndex::new(),
            values: HashMap::new(),
            sealed: HashMap::new(),
            sealed_count: 0,
            temporary: 0,
            temporary_bytes: 0,
            next_end: None,
        }
    }

    /// The claims of `value`, registering it when it is new.
    fn claims(&mut self, value: &str) -> &mut Claims {
        if !self.values.contains_key(value) {
            for form in encoded_forms(value) {
                self.index.insert(form);
            }
        }
        self.values.entry(Arc::from(value)).or_default()
    }

    /// Removes `value` when no claim is left on it.
    fn drop_unclaimed(&mut self, value: &str) {
        if self.values.get(value).is_some_and(Claims::is_empty) {
            self.values.remove(value);
            for form in encoded_forms(value) {
                self.index.remove(&form);
            }
        }
    }

    /// Whether `value` has a temporary claim until `end` or later.
    fn has_claim_until(&self, value: &str, end: Instant) -> bool {
        self.values
            .get(value)
            .and_then(|claims| claims.until)
            .is_some_and(|until| until >= end)
    }

    /// Gives `value` a temporary claim until `end` at least, then keeps the
    /// temporary values within their budget.
    fn claim_until(&mut self, value: &str, end: Instant) {
        let claims = self.claims(value);
        let is_new = claims.until.is_none();
        claims.until = Some(claims.until.map_or(end, |until| until.max(end)));
        if is_new {
            self.temporary += 1;
            self.temporary_bytes += value.len();
        }
        self.next_end = Some(self.next_end.map_or(end, |next| next.min(end)));
        while self.temporary > MAX_TEMPORARY || self.temporary_bytes > MAX_TEMPORARY_BYTES {
            let soonest = self
                .values
                .iter()
                .filter_map(|(value, claims)| claims.until.map(|until| (until, value)))
                .min()
                .map(|(_, value)| Arc::clone(value));
            let Some(soonest) = soonest else {
                break;
            };
            self.end_temporary(&soonest);
        }
    }

    /// Ends the temporary claim on `value`.
    fn end_temporary(&mut self, value: &str) {
        let Some(claims) = self.values.get_mut(value) else {
            return;
        };
        if claims.until.take().is_some() {
            self.temporary = self.temporary.saturating_sub(1);
            self.temporary_bytes = self.temporary_bytes.saturating_sub(value.len());
        }
        self.drop_unclaimed(value);
    }

    /// Ends every temporary claim that is over at `now`.
    fn sweep(&mut self, now: Instant) {
        let over: Vec<Arc<str>> = self
            .values
            .iter()
            .filter(|(_, claims)| claims.until.is_some_and(|until| until <= now))
            .map(|(value, _)| Arc::clone(value))
            .collect();
        for value in over {
            self.end_temporary(&value);
        }
        // At most one sweep a second, however the ends are spread.
        self.next_end = self
            .values
            .values()
            .filter_map(|claims| claims.until)
            .min()
            .map(|end| end.max(now + Duration::from_secs(1)));
    }

    /// Adds one holder to `value`.
    fn hold(&mut self, value: &str) {
        let claims = self.claims(value);
        claims.holders = claims.holders.saturating_add(1);
    }

    /// Drops one holder of `value`, which stays registered until `end`.
    fn release(&mut self, value: &str, end: Instant) {
        if let Some(claims) = self.values.get_mut(value) {
            claims.holders = claims.holders.saturating_sub(1);
            self.claim_until(value, end);
        }
    }

    /// Whether `fingerprint` is the current plaintext of `row`.
    fn is_current(&self, row: &str, fingerprint: u64) -> bool {
        self.sealed
            .get(row)
            .and_then(|sealed| sealed.generations.back())
            .is_some_and(|current| current.fingerprint == fingerprint)
    }

    /// Makes `values` the current plaintext of `row`.
    fn seal(&mut self, row: &str, fingerprint: u64, values: Vec<Arc<str>>, now: Instant) {
        for value in &values {
            self.hold(value);
        }
        self.sealed_count += 1;
        let sealed = self.sealed.entry(row.to_owned()).or_default();
        sealed.order = self.sealed_count;
        let mut replaced = Vec::new();
        sealed.generations.retain_mut(|generation| {
            let same = generation.fingerprint == fingerprint;
            if same {
                replaced.append(&mut generation.values);
            }
            !same
        });
        sealed.generations.push_back(Generation {
            fingerprint,
            values,
        });
        while sealed.generations.len() > SEALED_GENERATIONS {
            if let Some(oldest) = sealed.generations.pop_front() {
                replaced.extend(oldest.values);
            }
        }
        for value in replaced {
            self.release(&value, now + SEALED_LINGER);
        }
        while self.sealed.len() > MAX_SEALED_ROWS {
            let oldest = self
                .sealed
                .iter()
                .min_by_key(|(_, sealed)| sealed.order)
                .map(|(row, _)| row.clone());
            let Some(oldest) = oldest else {
                break;
            };
            self.retire_row(&oldest, now);
        }
    }

    /// Lets go of the plaintexts of one row.
    fn retire_row(&mut self, row: &str, now: Instant) {
        let generations = self.sealed.remove(row).unwrap_or_default().generations;
        for value in generations.into_iter().flat_map(|one| one.values) {
            self.release(&value, now + SEALED_LINGER);
        }
    }

    /// Lets go of every row `matches` picks.
    fn retire(&mut self, matches: impl Fn(&str) -> bool, now: Instant) {
        let rows: Vec<String> = self
            .sealed
            .keys()
            .filter(|row| matches(row))
            .cloned()
            .collect();
        for row in rows {
            self.retire_row(&row, now);
        }
    }
}

/// The process's registry.
fn registry() -> &'static RwLock<Registry> {
    static CELL: OnceLock<RwLock<Registry>> = OnceLock::new();
    CELL.get_or_init(|| RwLock::new(Registry::new()))
}

/// Runs `change` on the registry. A lock another thread panicked under is
/// still used: forgetting secrets would be worse than an uncounted claim.
fn with_registry<T>(change: impl FnOnce(&mut Registry) -> T) -> T {
    change(&mut registry().write().unwrap_or_else(PoisonError::into_inner))
}

/// Runs `read` on the registry, ending claims that are over first.
fn reading<T>(read: impl FnOnce(&Registry) -> T) -> T {
    let guard = registry().read().unwrap_or_else(PoisonError::into_inner);
    let due = guard.next_end.is_some_and(|end| end <= Instant::now());
    if !due {
        return read(&guard);
    }
    drop(guard);
    with_registry(|registry| {
        registry.sweep(Instant::now());
        read(registry)
    })
}

/// `value` as the registry keeps it; `None` when it is too short to match.
fn registrable(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (trimmed.len() >= MIN_SECRET_LEN).then_some(trimmed)
}

/// The ranges of `text` that registered secrets cover, in order.
pub(crate) fn secret_ranges(text: &str) -> Vec<Range<usize>> {
    reading(|registry| registry.index.matches(text))
}

/// True if `haystack` still contains any registered secret, in any of its
/// encoded forms (the check after redaction).
#[must_use]
pub fn contains_registered_secret(haystack: &str) -> bool {
    reading(|registry| registry.index.any(haystack))
}

/// Register a known secret so it is always scrubbed from logs and
/// diagnostics, for the life of the process.
///
/// For configuration and process credentials. Values shorter than 6 bytes
/// are ignored. A value that comes and goes uses
/// [`register_temporary_secret`], [`hold_secret`] or
/// [`register_sealed_secret`], so it does not stay in the registry every
/// log line is checked against.
///
/// Percent-encoded, base64, JSON-escaped and `Debug`-escaped forms are
/// scrubbed as well.
pub fn register_secret(value: impl AsRef<str>) {
    if let Some(value) = registrable(value.as_ref()) {
        with_registry(|registry| registry.claims(value).permanent = true);
    }
}

/// Register several secrets at once, as [`register_secret`] does.
pub fn register_secrets<I, S>(values: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for value in values {
        register_secret(value);
    }
}

/// Registers a secret with no owner in this process, such as a one-time
/// code or a token another machine will use, for a week.
///
/// Temporary values share a fixed budget. Past it the one closest to its
/// end is let go, so requests can't grow the registry without bound.
///
/// A token that lives longer is registered again each time it is accepted:
/// the week then runs from its last use, and a restart doesn't lose it. That
/// is cheap, since a claim with most of its week left is only looked up.
pub fn register_temporary_secret(value: impl AsRef<str>) {
    let Some(value) = registrable(value.as_ref()) else {
        return;
    };
    let end = Instant::now() + TEMPORARY_LIFE;
    if !reading(|registry| registry.has_claim_until(value, end - TEMPORARY_SLACK)) {
        with_registry(|registry| registry.claim_until(value, end));
    }
}

/// Registers the secrets of a credential handed to this process, as
/// [`register_temporary_secret`] does. In a JSON credential, the strings
/// count that are under a secret's name or aren't plainly words.
pub fn register_secret_bytes(value: &[u8]) {
    let values = secret_values(value, SealedContent::Credential);
    if values.is_empty() {
        return;
    }
    with_registry(|registry| {
        let end = Instant::now() + TEMPORARY_LIFE;
        for value in &values {
            registry.claim_until(value, end);
        }
    });
}

/// Registers a connection URL and, on its own, the password in it: a
/// driver's error quotes the password or a rewritten URL, not the text the
/// operator configured.
///
/// A password that is a word log lines need, such as `bookclerk` or the
/// URL's own user or database, is registered only as part of the URL. On its
/// own it would blank that word everywhere and say what the password is.
pub fn register_secret_url(url: &str) {
    register_secret(url);
    for password in url_passwords(url) {
        let decoded = percent_decode(password);
        if is_everyday_password(&decoded, url) {
            continue;
        }
        register_secret(decoded);
        register_secret(password);
    }
}

/// Whether `password` is a product word or another part of `url`.
fn is_everyday_password(password: &str, url: &str) -> bool {
    let same = |word: &str| password.eq_ignore_ascii_case(word);
    [
        "bookclerk",
        "postgres",
        "postgresql",
        "password",
        "database",
    ]
    .into_iter()
    .any(same)
        || url_parts_beside_password(url).any(|part| same(&percent_decode(part)))
}

/// The user, host and database `url` names.
fn url_parts_beside_password(url: &str) -> impl Iterator<Item = &str> {
    let rest = url.split_once("://").map_or("", |(_, rest)| rest);
    let (userinfo, place) = rest.rsplit_once('@').unwrap_or(("", rest));
    let user = userinfo.split(':').next();
    user.into_iter()
        .chain(place.split(['/', '?', '#', ':', ',']))
        .filter(|part| !part.is_empty())
}

/// The passwords as written in the userinfo of `url`, a whole URL.
///
/// A password should have `/`, `?`, `#` and `@` escaped. People paste ones
/// that don't, so a URL that can be read two ways gives both readings, and
/// an empty list means there is no password in either.
#[must_use]
pub fn url_passwords(url: &str) -> Vec<&str> {
    let Some((_, rest)) = url.split_once("://") else {
        return Vec::new();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let mut found: Vec<&str> = [authority, rest]
        .into_iter()
        .filter_map(|text| {
            let (userinfo, _) = text.rsplit_once('@')?;
            userinfo_password(userinfo)
        })
        .filter(|password| !password.is_empty())
        .collect();
    found.dedup();
    found
}

/// The password in `userinfo`, the text between `://` and an `@` that may
/// come after the host already. `host:8080/path` holds a port, not a password,
/// and the colons in `[::1]/path` belong to an address.
pub(crate) fn userinfo_password(userinfo: &str) -> Option<&str> {
    let address = userinfo
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .filter(|(host, _)| host.parse::<std::net::Ipv6Addr>().is_ok());
    let (user, password) = match address {
        Some((_, after)) if after.starts_with(['/', '?', '#']) => return None,
        Some((host, after)) => (host, after.strip_prefix(':')?),
        None => userinfo.split_once(':')?,
    };
    if user.contains(['/', '?', '#']) {
        return None;
    }
    let is_port = password
        .split_once(['/', '?', '#'])
        .is_some_and(|(port, _)| {
            (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit())
        });
    (!is_port).then_some(password)
}

/// Decodes `%XX` escapes; text that is not valid afterwards is kept as is.
fn percent_decode(text: &str) -> String {
    /// The value of one ASCII hex digit.
    fn hex(byte: u8) -> Option<u8> {
        char::from(byte)
            .to_digit(16)
            .and_then(|digit| u8::try_from(digit).ok())
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if let (b'%', Some(high), Some(low)) = (
            bytes[at],
            bytes.get(at + 1).copied().and_then(hex),
            bytes.get(at + 2).copied().and_then(hex),
        ) {
            out.push(high * 16 + low);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// What a sealed row holds, which decides how much of it is secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealedContent {
    /// A sign-in as a store or another library gave it, whose JSON describes
    /// the account beside its tokens; those labels must stay readable.
    Credential,
    /// A value somebody declared secret, such as a plugin's secret setting:
    /// all of it, and when it is JSON each string in it that is not under a
    /// descriptive name, even an ordinary word.
    Setting,
}

/// Registers the plaintext of one sealed row while the row exists.
///
/// Called where rows are sealed and unsealed, so no caller has to remember
/// to. Registering a new plaintext lets go of older ones, an hour later;
/// registering the same one again is cheap.
///
/// # Arguments
///
/// * `row` - What identifies the row in its table.
/// * `content` - What the row holds.
/// * `plaintext` - The unsealed bytes.
pub fn register_sealed_secret(row: &str, content: SealedContent, plaintext: &[u8]) {
    let mut hasher = DefaultHasher::new();
    hasher.write(plaintext);
    let fingerprint = hasher.finish();
    if reading(|registry| registry.is_current(row, fingerprint)) {
        return;
    }
    let values = secret_values(plaintext, content)
        .into_iter()
        .map(Arc::from)
        .collect();
    with_registry(|registry| registry.seal(row, fingerprint, values, Instant::now()));
}

/// Lets go of the plaintext of every sealed row `matches` picks, for rows
/// that were deleted. Their values stay registered for another hour.
///
/// # Arguments
///
/// * `matches` - Given a row as [`register_sealed_secret`] was, whether it
///   is gone.
pub fn retire_sealed_secrets(matches: impl Fn(&str) -> bool) {
    with_registry(|registry| registry.retire(matches, Instant::now()));
}

/// Keeps a value somebody typed registered until dropped, plus a minute for
/// log lines still on their way. From [`hold_secret`].
#[must_use = "the value is let go when this is dropped"]
pub struct SecretHold {
    /// The held value; `None` when it was too short to register.
    value: Option<zeroize::Zeroizing<String>>,
}

impl std::fmt::Debug for SecretHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretHold(<redacted>)")
    }
}

impl Drop for SecretHold {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            with_registry(|registry| registry.release(&value, Instant::now() + HOLD_LINGER));
        }
    }
}

/// Registers a value a signed-in person typed, such as a store password,
/// for as long as the attempt that uses it runs.
///
/// The person picks the value, so it must not stay: a "password" like
/// `user_id=42` would otherwise blank that text in every log line until the
/// daemon restarts. One that works is registered again as part of the
/// credential it is sealed in.
pub fn hold_secret(value: &str) -> SecretHold {
    let value = registrable(value).map(|value| zeroize::Zeroizing::new(value.to_owned()));
    if let Some(value) = &value {
        with_registry(|registry| registry.hold(value));
    }
    SecretHold { value }
}

/// Forget a secret [`register_secret`] or [`register_temporary_secret`]
/// registered, once nothing in the process holds it any more. Lines
/// captured while it was registered were scrubbed then. A value that is
/// also held or sealed stays registered for that.
pub fn unregister_secret(value: impl AsRef<str>) {
    if let Some(value) = registrable(value.as_ref()) {
        with_registry(|registry| {
            if let Some(claims) = registry.values.get_mut(value) {
                claims.permanent = false;
            }
            registry.end_temporary(value);
        });
    }
}

/// Test helper: forget every registered secret.
#[cfg(test)]
pub(crate) fn clear_registered_secrets() {
    with_registry(|registry| *registry = Registry::new());
}

/// The secret texts in `value`.
///
/// A JSON object or array gives the strings in it that are secret: those
/// under a sensitive name ([`is_sensitive_field`]) at any depth, and any
/// other that isn't plainly words, an address or a link. Names that describe
/// an account, a store or a time (`email`, `marketplace`, `expires_at`) are
/// never taken, since registering `amazon.com` would blank every line about
/// that store. A [`SealedContent::Setting`] also gives its words, and the
/// whole text. Any other text is one secret. Bytes that are not text give
/// their hex and base64 forms, the ways a log could show them.
fn secret_values(value: &[u8], content: SealedContent) -> Vec<String> {
    let declared_secret = match content {
        SealedContent::Credential => false,
        SealedContent::Setting => true,
    };
    let mut out = BTreeSet::new();
    match std::str::from_utf8(value) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(text) {
            Ok(document @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) => {
                collect_secret_strings(&document, declared_secret, &mut out);
                if declared_secret {
                    out.insert(text.to_owned());
                }
            }
            Ok(serde_json::Value::String(inner)) => {
                out.extend([text.to_owned(), inner]);
            }
            Ok(_) | Err(_) => {
                out.insert(text.to_owned());
            }
        },
        Err(_) => {
            let hex = hex(value);
            out.extend([hex.to_ascii_uppercase(), hex]);
            for alphabet in [BASE64, BASE64_URL] {
                out.insert(base64(value, alphabet));
            }
        }
    }
    out.iter()
        .filter_map(|value| registrable(value))
        .map(str::to_owned)
        .collect()
}

/// Adds the secret strings of `value`, a part of a JSON credential.
///
/// # Arguments
///
/// * `value` - The part.
/// * `sensitive` - Whether a name above it is a secret's.
/// * `out` - Where they go.
fn collect_secret_strings(value: &serde_json::Value, sensitive: bool, out: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::String(text) => {
            if sensitive || !is_plain_text(text) {
                out.insert(text.clone());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_secret_strings(item, sensitive, out);
            }
        }
        serde_json::Value::Object(fields) => {
            for (name, field) in fields {
                let named_secret = is_sensitive_field(name);
                if !named_secret && field.is_string() && is_descriptive_field(name) {
                    continue;
                }
                collect_secret_strings(field, sensitive || named_secret, out);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

/// Whether `name` in a credential describes the account, the store or a
/// time rather than carrying a secret.
fn is_descriptive_field(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "id" | "name"
            | "email"
            | "username"
            | "user"
            | "label"
            | "type"
            | "kind"
            | "domain"
            | "host"
            | "endpoint"
            | "url"
            | "origin"
            | "path"
            | "scope"
            | "version"
            | "language"
            | "country"
            | "region"
            | "locale"
            | "marketplace"
            | "expires"
    ) || [
        "_id", "_name", "_type", "_at", "_url", "_code", "_version", "_locale", "_domain",
        "_region", "_email",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
        && !name.ends_with("session_id")
        && !name.ends_with("auth_code")
        && !name.ends_with("authorization_code")
}

/// Whether `text`, under a name that says nothing about it, is words, an
/// e-mail address or a link rather than a secret. `active` must not be
/// blanked in every log line; `1a2b3c4d` may be a key.
fn is_plain_text(text: &str) -> bool {
    /// Letters alone, this long and unbroken, are no word.
    const MAX_WORD_LEN: usize = 20;
    let words = text
        .split([' ', '-', '_', '.'])
        .all(|word| word.len() < MAX_WORD_LEN && word.chars().all(char::is_alphabetic));
    let address = text.split_once('@').is_some_and(|(_, domain)| {
        domain.contains('.')
            && domain
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    });
    let link = text.contains("://") && !text.contains(['?', '#']) && url_passwords(text).is_empty();
    words || address || link
}

/// Every form `value` is matched in: itself, percent-encoded the ways URL
/// writers do, inside a JSON string, inside a `Debug` string, inside one of
/// those within the other, in hexadecimal, and in base64 at any offset
/// (`Basic` credentials put the name first).
fn encoded_forms(value: &str) -> BTreeSet<String> {
    let mut forms = BTreeSet::from([value.to_owned()]);
    for (keep, upper) in [
        // RFC 3986 unreserved only.
        ("-_.~", true),
        ("-_.~", false),
        // `encodeURIComponent`.
        ("-_.~!*'()", true),
        ("-_.~!*'()", false),
        // An HTML form, whose spaces are handled below.
        ("-_.*", true),
        ("-_.*", false),
        // `url`'s user name and password.
        ("-_.~!$%&'()*+,", true),
        // `url`'s query.
        ("-_.~!$%&'()*+,/:;=?@[\\]^`{|}", true),
    ] {
        forms.insert(percent_encode(value, keep, upper));
    }
    // Form encoding, which writes a space as `+`.
    if value.contains(' ') {
        let plus = value.replace(' ', "+");
        for upper in [true, false] {
            forms.insert(percent_encode(&plus, "-_.~", upper));
            forms.insert(percent_encode(&plus, "-_.*+", upper));
        }
        forms.insert(plus);
    }
    let escaped = [json_escape(value), debug_escape(value)];
    for once in &escaped {
        forms.insert(json_escape(once));
        forms.insert(debug_escape(once));
    }
    forms.extend(escaped);
    let hex = hex(value.as_bytes());
    forms.extend([hex.to_ascii_uppercase(), hex]);
    for alphabet in [BASE64, BASE64_URL] {
        for offset in 0..3 {
            let form = base64_within(value.as_bytes(), offset, alphabet);
            if form.len() >= MIN_BASE64_FORM {
                forms.insert(form);
            }
        }
    }
    // Sinks scrub line by line, so each line of a PEM key counts alone. Other
    // text of several lines may be a settings file, whose section names and
    // comments are no secrets.
    if value.contains("-----BEGIN ") {
        forms.extend(
            value
                .lines()
                .map(str::trim)
                .filter(|line| line.len() >= MIN_SECRET_LINE && !line.starts_with("-----"))
                .map(str::to_owned),
        );
    }
    forms.retain(|form| form.len() >= MIN_SECRET_LEN);
    forms
}

/// `bytes` in lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// Percent-encodes every byte that is not an ASCII letter or digit or in
/// `keep`, with hex digits in upper or lower case.
fn percent_encode(value: &str, keep: &str, upper: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let kept = byte.is_ascii_alphanumeric() || keep.as_bytes().contains(&byte);
        let _ = match (kept, upper) {
            (true, _) => write!(out, "{}", char::from(byte)),
            (false, true) => write!(out, "%{byte:02X}"),
            (false, false) => write!(out, "%{byte:02x}"),
        };
    }
    out
}

/// `value` as it appears between the quotes of a JSON string.
fn json_escape(value: &str) -> String {
    let quoted = serde_json::Value::from(value).to_string();
    quoted[1..quoted.len() - 1].to_owned()
}

/// `value` as it appears between the quotes of its `Debug` output.
fn debug_escape(value: &str) -> String {
    let quoted = format!("{value:?}");
    quoted[1..quoted.len() - 1].to_owned()
}

/// The standard base64 alphabet.
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// The URL-safe base64 alphabet.
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Unpadded base64 of `bytes`.
fn base64(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .chain([0; 2].iter())
            .take(3)
            .fold(0_usize, |group, byte| group << 8 | usize::from(*byte));
        for digit in 0..=chunk.len() {
            out.push(char::from(alphabet[group >> (18 - 6 * digit) & 63]));
        }
    }
    out
}

/// The base64 characters that `bytes` alone decides when `offset` other
/// bytes come before it in its first group and others may follow.
fn base64_within(bytes: &[u8], offset: usize, alphabet: &[u8; 64]) -> String {
    let mut padded = vec![0; offset];
    padded.extend_from_slice(bytes);
    let text = base64(&padded, alphabet);
    // The first characters also carry bits of what comes before, and the
    // last one bits of what follows, unless a group ends there.
    let start = (offset * 8).div_ceil(6);
    let end = padded.len() * 8 / 6;
    text.get(start..end).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests;
