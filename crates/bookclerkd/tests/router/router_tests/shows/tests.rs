//! A show followed by its address enters the library, queues its newest
//! three episodes and never gives its address back; later episodes are
//! downloaded and announced once; a feed that fails is tried again later.

use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use bookclerk_control_plane::{
    set_member_control_overrides, set_patron_scope, ControlOverrides, PatronScope, RuleEffect,
    ScopeField, ScopeRule,
};
use bookclerk_library::{
    DiscoverSubject, FollowedShow, JobKind, JobPayload, JobRecord, LibraryStore, ShowProblem,
};
use bookclerk_plugin_abi::{
    Credit, CreditRole, Episode, EpisodePage, ExpressionKind, MediaKind, ScanBook, WorkKind,
};
use bookclerk_source::{
    ContentSource, EpisodeListError, EpisodeQuery, FetchOptions, LoginOptions, PortalAuthMode,
    ScanOptions, ScanSummary, ShowSupport, SourceAccount, SourceBrand, SourceError, SourceFetch,
};
use chrono::{DateTime, Duration, Utc};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

/// The operator token of the harness.
const TOKEN: &str = "op-token-shows";

/// The store's plugin key and alias.
const PLUGIN: &str = "feeds";

/// The address the tests follow; no answer may hold its last part.
const ADDRESS: &str = "https://feeds.example.org/night-desk/k3y-of-one-listener";

/// What no answer may hold.
const KEY: &str = "k3y-of-one-listener";

/// Episodes on one page of the test's feed.
const PAGE: u32 = 4;

/// What the feed does when it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Answers.
    Up = 0,
    /// Asks to be left alone.
    Busy = 1,
    /// Does not answer.
    Down = 2,
    /// Is gone.
    Gone = 3,
    /// Answers its first page only.
    Breaks = 4,
    /// Answers, and has moved to a member's feed.
    Personal = 5,
}

/// A store that reads one show by address, with as many episodes as the
/// test says.
#[derive(Default)]
struct Feeds {
    /// Episodes published.
    episodes: AtomicU32,
    /// The episode whose date its last one carries; 0 for its own.
    dated_as: AtomicU32,
    /// The [`Mode`] it is in.
    mode: AtomicU8,
    /// Reads so far.
    reads: AtomicU32,
}

impl Feeds {
    /// Switches what a read does.
    fn set(&self, mode: Mode) {
        self.mode.store(mode as u8, Ordering::SeqCst);
    }

    /// Whether it is in `mode`.
    fn is(&self, mode: Mode) -> bool {
        self.mode.load(Ordering::SeqCst) == mode as u8
    }
}

/// A record of the show, or of an episode of it.
fn record(id: &str, title: &str, parent: Option<&str>) -> ScanBook {
    ScanBook {
        product_id: id.into(),
        title: title.into(),
        work_kind: WorkKind::Podcast,
        expression_kind: ExpressionKind::OriginalAudio,
        media_kind: MediaKind::Audio,
        parent_product_id: parent.map(str::to_owned),
        credits: vec![Credit {
            name: "Ana Reyes".into(),
            role: CreditRole::Author,
            ..Credit::default()
        }],
        ..ScanBook::default()
    }
}

/// Episode `n`, published `n` days after the first.
fn episode(n: u32) -> Episode {
    let at = DateTime::UNIX_EPOCH + Duration::days(20_000 + i64::from(n));
    Episode {
        record: ScanBook {
            published_at: Some(at.to_rfc3339()),
            ..record(
                &format!("ep-{n}"),
                &format!("Night {n}"),
                Some("night-desk"),
            )
        },
        number: n,
        duration_ms: 60_000,
        ..Episode::default()
    }
}

#[async_trait::async_trait]
impl ContentSource for Feeds {
    fn id(&self) -> &str {
        PLUGIN
    }

    fn plugin_key(&self) -> &str {
        PLUGIN
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        Some("feeds-1")
    }

    fn display_name(&self) -> &str {
        "Feeds"
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::None
    }

    fn portal_brand(&self) -> SourceBrand {
        SourceBrand {
            id: PLUGIN,
            name: "Feeds",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    fn show_support(&self) -> ShowSupport {
        ShowSupport::ByAddress
    }

    async fn list_episodes(&self, query: &EpisodeQuery) -> Result<EpisodePage, EpisodeListError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let address = query.address.as_ref().expect("an address").expose();
        assert!(query.show_id.is_empty() || query.show_id == "night-desk");
        if self.is(Mode::Busy) {
            return Err(EpisodeListError::RateLimited(Some(
                std::time::Duration::from_secs(7200),
            )));
        }
        if self.is(Mode::Down) || address.contains("silent") {
            return Err(EpisodeListError::Failed("no answer".into()));
        }
        if self.is(Mode::Gone) || address.contains("nothing") {
            return Err(EpisodeListError::NotFound("no feed".into()));
        }
        if address.contains("asks") {
            return Err(EpisodeListError::SignInNeeded("401".into()));
        }
        let count = self.episodes.load(Ordering::SeqCst);
        let token = format!("read-{count}");
        if query.token == token {
            return Ok(EpisodePage {
                unchanged: true,
                token,
                next_check_ms: 3_600_000,
                ..EpisodePage::default()
            });
        }
        let from: u32 = if query.cursor.is_empty() {
            count
        } else if self.is(Mode::Breaks) {
            return Err(EpisodeListError::Failed("cut off".into()));
        } else {
            query.cursor.parse().expect("our own cursor")
        };
        let to = from.saturating_sub(PAGE);
        let last = to == 0;
        Ok(EpisodePage {
            show: if query.cursor.is_empty() {
                record("night-desk", "Night Desk", None)
            } else {
                ScanBook::default()
            },
            episodes: (to + 1..=from)
                .rev()
                .map(|n| {
                    let mut given = episode(n);
                    let dated_as = self.dated_as.load(Ordering::SeqCst);
                    if n == count && dated_as > 0 {
                        given.record.published_at = episode(dated_as).record.published_at;
                    }
                    given
                })
                .collect(),
            next_cursor: if last { String::new() } else { to.to_string() },
            token: if last { token } else { String::new() },
            next_check_ms: 3_600_000,
            personal: address.contains("member") || self.is(Mode::Personal),
            moved_to: self
                .is(Mode::Personal)
                .then(|| format!("https://member.example.org/{KEY}")),
            ..EpisodePage::default()
        })
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        Err(SourceError::api("no sign-in"))
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: ScanOptions,
    ) -> bookclerk_source::Result<ScanSummary> {
        Err(SourceError::api("nothing to scan"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &FetchOptions,
    ) -> bookclerk_source::Result<SourceFetch> {
        Err(SourceError::api("not in this test"))
    }
}

/// The daemon with the feed store, and a member.
struct Harness {
    /// Its state, for the job.
    state: Arc<crate::api::AppState>,
    /// Its routes.
    app: axum::Router,
    /// Its library.
    library: LibraryStore,
    /// The feed store.
    feeds: Arc<Feeds>,
    /// The member's session.
    cookie: String,
    /// The member's user id.
    user: i64,
}

/// A [`Harness`] whose show has `episodes` episodes.
async fn harness(episodes: u32) -> Harness {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let feeds = Arc::new(Feeds {
        episodes: AtomicU32::new(episodes),
        ..Feeds::default()
    });
    let store: Arc<dyn ContentSource> = Arc::clone(&feeds) as _;
    state.sources.write().await.register(store);
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let user = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    Harness {
        state,
        app,
        library,
        feeds,
        cookie,
        user,
    }
}

impl Harness {
    /// Sends one request as the member. The answer never holds the key.
    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .header(header::COOKIE, &self.cookie)
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(KEY), "{path}: {text}");
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    /// Follows the show at `address` with `rest` of the body.
    async fn follow(&self, address: &str, rest: Value) -> (StatusCode, Value) {
        let mut body = json!({ "address": address });
        for (name, value) in rest.as_object().unwrap() {
            body[name] = value.clone();
        }
        self.send(Method::POST, "/api/shows", Some(body)).await
    }

    /// The jobs of `kind`, whatever their state.
    async fn jobs(&self, kind: JobKind) -> Vec<JobRecord> {
        let mut jobs = self.library.list_jobs(100).await.unwrap();
        jobs.retain(|job| job.kind == kind);
        jobs
    }

    /// The one show.
    async fn show(&self) -> FollowedShow {
        self.library
            .followed_show_of(PLUGIN, "night-desk")
            .await
            .unwrap()
            .expect("the show")
    }

    /// Runs the refresh job now, the show due when `due`.
    async fn refresh(&self, due: bool) -> String {
        if due {
            let past = Utc::now() - Duration::minutes(1);
            let show = self.show().await;
            self.library.defer_show(&show.id, past).await.unwrap();
        }
        let payload = JobPayload {
            plugin_instance_id: Some("feeds-1".into()),
            plugin_id: Some(PLUGIN.into()),
            ..JobPayload::default()
        };
        crate::shows::run_show_refresh(&self.state, &payload, None)
            .await
            .unwrap()
    }

    /// The titles of the member's notifications, newest first.
    async fn notices(&self) -> Vec<String> {
        let inbox = self.library.inbox(self.user, None, 20).await.unwrap();
        inbox
            .items
            .into_iter()
            .map(|item| item.notification.notification.title)
            .collect()
    }
}

/// A new follow brings the newest three episodes; the next one is
/// downloaded at the store's pace and announced, once.
#[tokio::test]
async fn a_followed_show_brings_its_newest_and_then_each_new_episode() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    let (status, show) = h.follow(ADDRESS, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{show}");
    assert_eq!(show["title"], "Night Desk");
    assert_eq!(show["site"], "feeds.example.org");
    assert_eq!(show["notify"], true);
    assert_eq!(show["downloads"], "new");
    assert!(show["checked_at"].is_string(), "it was read whole: {show}");
    assert!(show["work_id"].is_string(), "{show}");
    let queued = h.jobs(JobKind::Acquire).await;
    assert_eq!(queued.len(), 3);
    assert!(queued.iter().all(|job| !job.payload.paced));

    let (status, list) = h.send(Method::GET, "/api/shows", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["shows"], json!([show]));

    // Following it again changes nothing.
    let (status, again) = h.follow(ADDRESS, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["id"], show["id"]);
    assert_eq!(h.jobs(JobKind::Acquire).await.len(), 3);

    // It is not due, then due with nothing new.
    let reads = h.feeds.reads.load(Ordering::SeqCst);
    h.refresh(false).await;
    assert_eq!(h.feeds.reads.load(Ordering::SeqCst), reads);
    let said = h.refresh(true).await;
    assert!(said.contains("1 show(s) read, 0 new"), "{said}");
    assert!(h.notices().await.is_empty());

    h.feeds.episodes.store(5, Ordering::SeqCst);
    let said = h.refresh(true).await;
    assert!(said.contains("1 new"), "{said}");
    assert_eq!(h.notices().await, ["New from Night Desk: Night 5"]);
    let queued = h.jobs(JobKind::Acquire).await;
    assert_eq!(queued.len(), 4);
    assert_eq!(queued.iter().filter(|job| job.payload.paced).count(), 1);
    h.refresh(true).await;
    assert_eq!(h.notices().await.len(), 1);
    assert_eq!(h.jobs(JobKind::Acquire).await.len(), 4);
    // The address is in no job either.
    let jobs = format!("{:?}", h.library.list_jobs(100).await.unwrap());
    assert!(!jobs.contains(KEY));
}

/// An episode that shares the newest one's date is new; one dated before it
/// is kept and neither downloaded nor announced.
#[tokio::test]
async fn an_episode_is_new_by_its_date() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    h.follow(ADDRESS, json!({"notify": true})).await;
    let before = h.jobs(JobKind::Acquire).await.len();
    for (count, dated_as, new) in [(5, 4, 1), (6, 2, 1)] {
        h.feeds.dated_as.store(dated_as, Ordering::SeqCst);
        h.feeds.episodes.store(count, Ordering::SeqCst);
        h.refresh(true).await;
        assert_eq!(h.notices().await.len(), new, "episode {count}");
        assert_eq!(h.jobs(JobKind::Acquire).await.len(), before + new);
    }
    assert_eq!(h.notices().await, ["New from Night Desk: Night 5"]);
}

/// A long show is read to its end by the job, and its old episodes are
/// neither downloaded nor announced.
#[tokio::test]
async fn a_long_history_is_read_in_the_background() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(11).await;
    let (status, show) = h.follow(ADDRESS, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{show}");
    assert!(show["checked_at"].is_null(), "{show}");
    assert_eq!(h.jobs(JobKind::ShowRefresh).await.len(), 1);

    let said = h.refresh(false).await;
    assert!(said.contains("1 show(s) read, 0 new"), "{said}");
    let id = h.show().await.id;
    let all = h.library.newest_show_episodes(&id, 50).await.unwrap();
    assert_eq!(all.len(), 11);
    assert_eq!(h.jobs(JobKind::Acquire).await.len(), 3);
    assert!(h.notices().await.is_empty());

    // A reading that breaks off still hands on what was new on its page.
    h.feeds.episodes.store(12, Ordering::SeqCst);
    h.feeds.set(Mode::Breaks);
    let said = h.refresh(true).await;
    assert!(said.contains("1 not read"), "{said}");
    assert_eq!(h.notices().await, ["New from Night Desk: Night 12"]);
    assert_eq!(h.jobs(JobKind::Acquire).await.len(), 4);
    h.feeds.set(Mode::Up);
    h.refresh(true).await;
    assert_eq!(h.notices().await.len(), 1);
}

/// What a person wants of a show is their own to change, and a show nobody
/// follows is not read.
#[tokio::test]
async fn a_follow_is_changed_and_ended() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    let (_, show) = h
        .follow(ADDRESS, json!({"downloads": "none", "notify": false}))
        .await;
    assert_eq!(show["downloads"], "none");
    assert!(h.jobs(JobKind::Acquire).await.is_empty());
    h.feeds.episodes.store(5, Ordering::SeqCst);
    h.refresh(true).await;
    assert!(h.jobs(JobKind::Acquire).await.is_empty());
    assert!(h.notices().await.is_empty());

    let path = format!("/api/shows/{}/follow", show["id"].as_str().unwrap());
    let (status, changed) = h
        .send(Method::PUT, &path, Some(json!({"downloads": "new"})))
        .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["notify"], false, "left out, so kept");
    assert_eq!(h.jobs(JobKind::Acquire).await.len(), 3);
    let (status, _) = h
        .send(Method::PUT, "/api/shows/none/follow", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for _ in 0..2 {
        let (status, _) = h.send(Method::DELETE, &path, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let (_, list) = h.send(Method::GET, "/api/shows", None).await;
    assert_eq!(list["shows"], json!([]));
    let said = h.refresh(true).await;
    assert!(said.starts_with("0 show(s) read"), "{said}");

    // Followed again, it is the same show and goes on.
    let (status, back) = h.send(Method::PUT, &path, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(back["notify"], true);
}

/// A show nobody followed for a while starts anew for the next follower,
/// whichever way they follow it: the newest three as they are now, and no
/// word of what came out in between.
#[tokio::test]
async fn a_show_followed_again_starts_with_its_newest() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    let (_, show) = h.follow(ADDRESS, json!({"downloads": "none"})).await;
    let path = format!("/api/shows/{}/follow", show["id"].as_str().unwrap());
    let mut titles = 0;
    // The second time its new episodes fill more than a page.
    for (count, by_address) in [(8, false), (20, true)] {
        h.send(Method::DELETE, &path, None).await;
        h.feeds.episodes.store(count, Ordering::SeqCst);
        let (status, back) = if by_address {
            h.follow(ADDRESS, json!({})).await
        } else {
            h.send(Method::PUT, &path, Some(json!({}))).await
        };
        assert_eq!(status, StatusCode::OK, "{back}");
        titles += 3;
        let jobs = h.jobs(JobKind::Acquire).await;
        assert_eq!(jobs.len(), titles);
        let id = h.show().await.id;
        let newest = h.library.newest_show_episodes(&id, 1).await.unwrap();
        assert_eq!(newest[0].product_id, format!("ep-{count}"));
        h.refresh(true).await;
        assert_eq!(h.jobs(JobKind::Acquire).await.len(), titles);
        assert!(h.notices().await.is_empty());
        let all = h.library.newest_show_episodes(&id, 50).await.unwrap();
        assert_eq!(all.len(), usize::try_from(count).unwrap());
    }

    // While nobody follows it, following needs its site to answer.
    h.send(Method::DELETE, &path, None).await;
    for (mode, expected) in [
        (Mode::Down, StatusCode::SERVICE_UNAVAILABLE),
        (Mode::Personal, StatusCode::BAD_REQUEST),
    ] {
        h.feeds.set(mode);
        let (status, answer) = h.send(Method::PUT, &path, Some(json!({}))).await;
        assert_eq!(status, expected, "{answer}");
    }
    let me = DiscoverSubject::User(h.user);
    assert!(h.library.shows_followed_by(&me).await.unwrap().is_empty());
}

/// A library that downloads no episodes follows shows without any.
#[tokio::test]
async fn nothing_is_downloaded_when_the_library_downloads_no_episodes() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    h.state.config.write().await.library.download_episodes = false;
    let (status, _) = h.follow(ADDRESS, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    h.feeds.episodes.store(5, Ordering::SeqCst);
    h.refresh(true).await;
    assert!(h.jobs(JobKind::Acquire).await.is_empty());
    assert_eq!(h.notices().await.len(), 1);
}

/// A feed that fails says why on its row and waits longer each time; one
/// that asks for time gets it and is not called broken.
#[tokio::test]
async fn a_feed_that_fails_waits() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    h.follow(ADDRESS, json!({})).await;
    h.feeds.set(Mode::Down);
    let mut waited = Duration::zero();
    for failures in 1..=3 {
        h.refresh(true).await;
        let show = h.show().await;
        assert_eq!(show.failures, failures);
        assert_eq!(show.problem, Some(ShowProblem::Unavailable));
        let wait = show.next_check_at - Utc::now();
        assert!(wait > waited, "{wait} after {waited}");
        waited = wait;
    }
    h.feeds.set(Mode::Busy);
    h.refresh(true).await;
    let show = h.show().await;
    assert_eq!(show.failures, 3, "not a failure");
    assert!(show.next_check_at > Utc::now() + Duration::minutes(110));
    h.feeds.set(Mode::Gone);
    h.refresh(true).await;
    assert_eq!(h.show().await.problem, Some(ShowProblem::NotFound));
    h.feeds.set(Mode::Up);
    h.refresh(true).await;
    let show = h.show().await;
    assert_eq!((show.failures, show.problem), (0, None));
}

/// A followed show that becomes one member's own is left as it was: nothing
/// new is kept, downloaded or announced, and its address stays. It goes on
/// where it was once it is open again.
#[tokio::test]
async fn a_show_that_becomes_a_members_own_is_left_alone() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    h.follow(ADDRESS, json!({})).await;
    h.refresh(true).await;
    let before = h.show().await;
    let newest = h.library.newest_episode_at(&before.id).await.unwrap();
    let address = h.library.show_address(&before).await.unwrap();
    let jobs = h.jobs(JobKind::Acquire).await.len();

    h.feeds.set(Mode::Personal);
    h.feeds.episodes.store(6, Ordering::SeqCst);
    h.refresh(true).await;
    let show = h.show().await;
    assert_eq!(
        (show.failures, show.problem),
        (1, Some(ShowProblem::Personal))
    );
    assert_eq!((&show.token, &show.site), (&before.token, &before.site));
    assert_eq!(h.library.show_address(&show).await.unwrap(), address);
    let now = h.library.newest_episode_at(&show.id).await.unwrap();
    assert_eq!(now, newest);
    assert_eq!(h.jobs(JobKind::Acquire).await.len(), jobs);
    assert!(h.notices().await.is_empty());

    h.feeds.set(Mode::Up);
    h.refresh(true).await;
    assert_eq!(h.show().await.problem, None);
    let now = h.library.newest_episode_at(&show.id).await.unwrap();
    assert!(now > newest);
}

/// What cannot be followed is refused and leaves nothing behind.
#[tokio::test]
async fn a_show_that_cannot_be_followed_leaves_nothing() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let h = harness(4).await;
    for (address, expected) in [
        (format!("ftp://feeds.example.org/{KEY}"), 400),
        (format!("https://me:{KEY}@feeds.example.org/"), 400),
        (format!("https://feeds.example.org/member/{KEY}"), 400),
        (format!("https://feeds.example.org/asks/{KEY}"), 400),
        (format!("https://feeds.example.org/nothing/{KEY}"), 404),
        (format!("https://feeds.example.org/silent/{KEY}"), 503),
    ] {
        let (status, answer) = h.follow(&address, json!({})).await;
        assert_eq!(status.as_u16(), expected, "{address}: {answer}");
        assert!(answer["error"].is_string(), "{answer}");
    }
    let (status, _) = h.follow(ADDRESS, json!({"store": "another"})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A body of the wrong shape is refused without being repeated.
    let (status, _) = h.follow(ADDRESS, json!({"downloads": KEY})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let hide = PatronScope {
        rules: vec![ScopeRule {
            field: ScopeField::Author,
            value: "Ana Reyes".into(),
            effect: RuleEffect::Exclude,
        }],
        ..PatronScope::default()
    };
    set_patron_scope(&h.library, h.user, Some(hide))
        .await
        .unwrap();
    let (status, answer) = h.follow(ADDRESS, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    set_patron_scope(&h.library, h.user, None).await.unwrap();

    let overrides = ControlOverrides {
        link_accounts: Some(false),
        ..ControlOverrides::default()
    };
    set_member_control_overrides(&h.library, h.user, overrides)
        .await
        .unwrap();
    let (status, answer) = h.follow(ADDRESS, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");

    assert!(h
        .library
        .followed_show_of(PLUGIN, "night-desk")
        .await
        .unwrap()
        .is_none());
    let me = DiscoverSubject::User(h.user);
    assert!(h.library.shows_followed_by(&me).await.unwrap().is_empty());
    let accounts = h.library.list_accounts_for_plugin(PLUGIN).await.unwrap();
    assert!(accounts.is_empty());
}
