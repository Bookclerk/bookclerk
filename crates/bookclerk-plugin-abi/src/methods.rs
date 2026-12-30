//! Role capability method names (camelCase on the wire).
//!
//! Each submodule exposes a single [`NAME`](health::NAME) constant equal to
//! the corresponding `ContentSource` / `RemoteLibrary` / `Oidc` /
//! `MetadataProvider` / `MediaDownloader` / `MetadataFiles` / `Notifier` /
//! `NotificationRaiser` / `AiModels` / `AiRunner` / `Provisioning` /
//! `ObservabilityDestination` / `Cli` /
//! `EventConsumer` / `EventPublisher` / `QueueConsumer` / `QueueProducer` /
//! `PluginWorker` method in
//! `schema/plugin.capnp`. Prefer these constants over string literals when
//! dispatching or documenting capabilities.
//!
//! [`METHOD_NAMES`] enumerates every known method for discovery / schema
//! drift tests. Flat `UPPER_SNAKE` aliases live under [`names`].

/// All known capability method names for discovery, docs, and schema checks.
///
/// Order is stable for readability; `scripts/gen-plugin-abi.py --check`
/// verifies this list against `schema/plugin.capnp`.
pub const METHOD_NAMES: &[&str] = &[
    shutdown::NAME,
    health::NAME,
    diagnose::NAME,
    start::NAME,
    stop::NAME,
    event::NAME,
    publish::NAME,
    queue::NAME,
    send::NAME,
    send_batch::NAME,
    poll_events::NAME,
    ack_events::NAME,
    scan_library::NAME,
    sync_listening::NAME,
    listening_sessions::NAME,
    authenticate_user::NAME,
    clients::NAME,
    describe::NAME,
    invoke::NAME,
    login::NAME,
    login_start::NAME,
    login_complete::NAME,
    login_request::NAME,
    scan::NAME,
    fetch_title::NAME,
    search_catalog::NAME,
    expand_candidates::NAME,
    purchase_hint::NAME,
    purchase_hints::NAME,
    quality_offers::NAME,
    refresh_credentials::NAME,
    list_deals::NAME,
    list_series::NAME,
    list_contributor::NAME,
    list_feeds::NAME,
    read_feed::NAME,
    read_personal_state::NAME,
    write_personal_state::NAME,
    list_wanted_titles::NAME,
    list_episodes::NAME,
    list_accounts::NAME,
    catalog_detail::NAME,
    revoke_account::NAME,
    lookup::NAME,
    search::NAME,
    chapters::NAME,
    editions::NAME,
    passages::NAME,
    person::NAME,
    download_media::NAME,
    parse::NAME,
    render::NAME,
    validate_destination::NAME,
    check_deliverability::NAME,
    raise::NAME,
    models::NAME,
    run::NAME,
    provision::NAME,
    deprovision::NAME,
    put::NAME,
    get::NAME,
    exists::NAME,
    list::NAME,
    copy::NAME,
    delete::NAME,
];

/// Graceful guest teardown before the host closes the transport.
pub mod shutdown {
    /// Wire method name `"shutdown"`.
    pub const NAME: &str = "shutdown";
}

/// Connectivity / configuration probe.
///
/// Result: [`crate::HealthOk`].
pub mod health {
    /// Wire method name `"health"`.
    pub const NAME: &str = "health";
}

/// Human-readable diagnostic lines for `bookclerk plugins diagnose`.
///
/// Result: [`crate::DiagnoseResult`].
pub mod diagnose {
    /// Wire method name `"diagnose"`.
    pub const NAME: &str = "diagnose";
}

/// Start background watchers (Cap'n Proto `RemoteLibrary.start`).
pub mod start {
    /// Wire method name `"start"`.
    pub const NAME: &str = "start";
}

/// Stop background watchers started by [`start`] (Cap'n Proto `RemoteLibrary.stop`).
pub mod stop {
    /// Wire method name `"stop"`.
    pub const NAME: &str = "stop";
}

/// Deliver one ordered batch of domain events (Cap'n Proto `EventConsumer.event`).
pub mod event {
    /// Wire method name `"event"`.
    pub const NAME: &str = "event";
}

/// Append one guest event to the host outbox (Cap'n Proto `EventPublisher.publish`).
///
/// Params: [`crate::PluginEvent`]. Result: [`crate::PublishOk`].
pub mod publish {
    /// Wire method name `"publish"`.
    pub const NAME: &str = "publish";
}

/// Read one page of past outbox events (Cap'n Proto `EventPublisher.read`).
///
/// Params: [`crate::EventReadRequest`]. Result: [`crate::EventReadPage`].
pub mod read {
    /// Wire method name `"read"`.
    pub const NAME: &str = "read";
}

/// Deliver one ordered batch of queue messages (Cap'n Proto `QueueConsumer.queue`).
///
/// Params: [`crate::QueueBatch`]. Result: one [`crate::QueueResult`] per message.
pub mod queue {
    /// Wire method name `"queue"`.
    pub const NAME: &str = "queue";
}

/// Run one cron fire (Cap'n Proto `ScheduledHandler.scheduled`).
///
/// Params: [`crate::ScheduledController`]. Result: empty.
pub mod scheduled {
    /// Wire method name `"scheduled"`.
    pub const NAME: &str = "scheduled";
}

/// Send one message into a granted queue (Cap'n Proto `QueueProducer.send`),
/// or deliver one notification to one destination (Cap'n Proto
/// `Notifier.send`).
///
/// Params: [`crate::QueueSendMessage`] / [`crate::NotifySendParams`].
/// Result: [`crate::QueueSendOk`] / [`crate::NotifySent`].
pub mod send {
    /// Wire method name `"send"`.
    pub const NAME: &str = "send";
}

/// Send a batch of messages into a granted queue (Cap'n Proto
/// `QueueProducer.sendBatch`).
///
/// Params: a list of [`crate::QueueSendMessage`] plus a default delay.
/// Result: [`crate::QueueSendOk`].
pub mod send_batch {
    /// Wire method name `"sendBatch"`.
    pub const NAME: &str = "sendBatch";
}

/// Poll for plugin-observed external users after [`start`].
///
/// Params: [`crate::EventPollParams`]. Result: [`crate::EventPollResult`].
pub mod poll_events {
    /// Wire method name `"pollEvents"`.
    pub const NAME: &str = "pollEvents";
}

/// Acknowledge users a [`poll_events`] reply handed over.
///
/// Params: [`crate::EventAckParams`].
pub mod ack_events {
    /// Wire method name `"ackEvents"`.
    pub const NAME: &str = "ackEvents";
}

/// Trigger an integration library scan against a remote server (e.g. ABS).
///
/// Params: [`crate::ScanLibraryParams`].
pub mod scan_library {
    /// Wire method name `"scanLibrary"`.
    pub const NAME: &str = "scanLibrary";
}

/// Pull listening-progress snapshots; host upserts tagged with the plugin id.
///
/// Result: [`crate::SyncListeningResult`].
pub mod sync_listening {
    /// Wire method name `"syncListening"`.
    pub const NAME: &str = "syncListening";
}

/// Read the listening sessions the remote library recorded, a page at a time.
///
/// Params: [`crate::ListeningSessionsParams`].
/// Result: [`crate::ListeningSessionsResult`].
pub mod listening_sessions {
    /// Wire method name `"listeningSessions"`.
    pub const NAME: &str = "listeningSessions";
}

/// Validate a username/password against a remote IdP (Cap'n Proto
/// `Oidc.authenticateUser`) and return an external user.
///
/// Params: [`crate::AuthenticateUserParams`].
pub mod authenticate_user {
    /// Wire method name `"authenticateUser"`.
    pub const NAME: &str = "authenticateUser";
}

/// Edition records for a set of identifiers (Cap'n Proto
/// `MetadataProvider.lookup`).
///
/// Params: [`crate::MetadataLookupParams`]. Result: [`crate::MetadataRecords`].
pub mod lookup {
    /// Wire method name `"lookup"`.
    pub const NAME: &str = "lookup";
}

/// Edition records matching a title and author (Cap'n Proto
/// `MetadataProvider.search`).
///
/// Params: [`crate::MetadataSearchParams`]. Result: [`crate::MetadataRecords`].
pub mod search {
    /// Wire method name `"search"`.
    pub const NAME: &str = "search";
}

/// Chapter layout of one edition (Cap'n Proto `MetadataProvider.chapters`).
///
/// Params: [`crate::MetadataChaptersParams`]. Result: [`crate::MetadataChapters`].
pub mod chapters {
    /// Wire method name `"chapters"`.
    pub const NAME: &str = "chapters";
}

/// The work each identifier belongs to and that work's other editions
/// (Cap'n Proto `MetadataProvider.editions`).
///
/// Params: [`crate::MetadataEditionsParams`]. Result: [`crate::MetadataEditions`].
pub mod editions {
    /// Wire method name `"editions"`.
    pub const NAME: &str = "editions";
}

/// Free-licensed text about one work, such as an encyclopedia plot summary
/// (Cap'n Proto `MetadataProvider.passages`).
///
/// Params: [`crate::MetadataPassagesParams`]. Result: [`crate::MetadataPassages`].
pub mod passages {
    /// Wire method name `"passages"`.
    pub const NAME: &str = "passages";
}

/// A biography and a picture of one author or narrator (Cap'n Proto
/// `MetadataProvider.person`).
///
/// Params: [`crate::MetadataPersonParams`]. Result: [`crate::MetadataPerson`].
pub mod person {
    /// Wire method name `"person"`.
    pub const NAME: &str = "person";
}

/// Cover image bodies streamed into a host sink (Cap'n Proto
/// `MediaDownloader.downloadMedia`).
///
/// Params: [`crate::MediaDownloadParams`] plus a host-served
/// [`crate::Destination`]. Result: [`crate::DownloadResults`].
pub mod download_media {
    /// Wire method name `"downloadMedia"`.
    pub const NAME: &str = "downloadMedia";
}

/// What one metadata file says (Cap'n Proto `MetadataFiles.parse`).
///
/// Params: [`crate::MetadataFileParseParams`]. Result:
/// [`crate::MetadataFileParsed`].
pub mod parse {
    /// Wire method name `"parse"`.
    pub const NAME: &str = "parse";
}

/// A metadata file's bytes with chosen fields rewritten (Cap'n Proto
/// `MetadataFiles.render`).
///
/// Params: [`crate::MetadataFileRenderParams`]. Result:
/// [`crate::MetadataFileRendered`].
pub mod render {
    /// Wire method name `"render"`.
    pub const NAME: &str = "render";
}

/// Normalise and check a patron's address on a notifier (Cap'n Proto
/// `Notifier.validateDestination`).
///
/// Params: [`crate::NotifyValidateParams`]. Result:
/// [`crate::NotifyValidated`].
pub mod validate_destination {
    /// Wire method name `"validateDestination"`.
    pub const NAME: &str = "validateDestination";
}

/// Run the operator's deliverability check on a notifier (Cap'n Proto
/// `Notifier.checkDeliverability`).
///
/// Params: [`crate::NotifyDeliverabilityParams`]. Result:
/// [`crate::NotifyDeliverabilityReport`].
pub mod check_deliverability {
    /// Wire method name `"checkDeliverability"`.
    pub const NAME: &str = "checkDeliverability";
}

/// Raise a notification type the plugin declared (Cap'n Proto
/// `NotificationRaiser.raise`).
///
/// Params: [`crate::NotifyRaiseParams`]. Result: [`crate::NotifyRaised`].
pub mod raise {
    /// Wire method name `"raise"`.
    pub const NAME: &str = "raise";
}

/// Report what became of messages a notifier sent (Cap'n Proto
/// `NotificationRaiser.report`).
///
/// Params: [`crate::NotifyReportParams`]. Result: [`crate::NotifyReported`].
pub mod report {
    /// Wire method name `"report"`.
    pub const NAME: &str = "report";
}

/// List the models a plugin serves (Cap'n Proto `AiModels.models`).
///
/// Result: [`crate::AiModelList`].
pub mod models {
    /// Wire method name `"models"`.
    pub const NAME: &str = "models";
}

/// Run one model on one input (Cap'n Proto `AiModels.run` on a model
/// plugin, `AiRunner.run` on the `AI` binding).
///
/// Params: [`crate::AiRunParams`]. Result: [`crate::AiRunOk`].
pub mod run {
    /// Wire method name `"run"`.
    pub const NAME: &str = "run";
}

/// Run a guided setup with the operator's grant (Cap'n Proto
/// `Provisioning.provision`).
///
/// Params: [`crate::ProvisionRequest`]. Result: [`crate::Provisioned`].
pub mod provision {
    /// Wire method name `"provision"`.
    pub const NAME: &str = "provision";
}

/// Remove what a guided setup created (Cap'n Proto
/// `Provisioning.deprovision`).
///
/// Params: [`crate::DeprovisionRequest`].
pub mod deprovision {
    /// Wire method name `"deprovision"`.
    pub const NAME: &str = "deprovision";
}

/// Send one batch of log records (Cap'n Proto
/// `ObservabilityDestination.logs`).
///
/// Params: [`crate::ObservabilityBatch`]. Result: [`crate::ObservabilityOutcome`].
pub mod logs {
    /// Wire method name `"logs"`.
    pub const NAME: &str = "logs";
}

/// Send one batch of spans (Cap'n Proto `ObservabilityDestination.traces`).
///
/// Params: [`crate::ObservabilityBatch`]. Result: [`crate::ObservabilityOutcome`].
pub mod traces {
    /// Wire method name `"traces"`.
    pub const NAME: &str = "traces";
}

/// Send one batch of metric data points (Cap'n Proto
/// `ObservabilityDestination.metrics`).
///
/// Params: [`crate::ObservabilityBatch`]. Result: [`crate::ObservabilityOutcome`].
pub mod metrics {
    /// Wire method name `"metrics"`.
    pub const NAME: &str = "metrics";
}

/// Plugin-provided OIDC client templates (Cap'n Proto `Oidc.clients`).
pub mod clients {
    /// Wire method name `"clients"`.
    pub const NAME: &str = "clients";
}

/// Return the guest's declared CLI schema ([`crate::CliSchema`]; Cap'n Proto
/// `PluginCli.describe`). Also the root `PluginWorker.describe` identity call.
pub mod describe {
    /// Wire method name `"describe"`.
    pub const NAME: &str = "describe";
}

/// Invoke a declared plugin CLI command (Cap'n Proto `PluginCli.invoke`).
///
/// Params: [`crate::CliInvokeParams`]. Result: [`crate::CliInvokeResult`].
pub mod invoke {
    /// Wire method name `"invoke"`.
    pub const NAME: &str = "invoke";
}

/// Password-style source login; host seals returned credentials.
///
/// Params: [`crate::LoginParams`]. Result: [`crate::LoginResult`].
pub mod login {
    /// Wire method name `"login"`.
    pub const NAME: &str = "login";
}

/// Begin interactive OAuth (returns browser URL + session id).
///
/// Params: [`crate::LoginParams`]. Result: [`crate::LoginStartResult`].
pub mod login_start {
    /// Wire method name `"loginStart"`.
    pub const NAME: &str = "loginStart";
}

/// Finish interactive OAuth after the operator completes the browser flow.
///
/// Params: [`crate::LoginCompleteParams`]. Result: [`crate::LoginResult`].
pub mod login_complete {
    /// Wire method name `"loginComplete"`.
    pub const NAME: &str = "loginComplete";
}

/// Answer one browser request of a sign-in the host serves on the library's
/// origin.
///
/// Params: [`crate::SignInRequest`]. Result: [`crate::SignInResponse`].
pub mod login_request {
    /// Wire method name `"loginRequest"`.
    pub const NAME: &str = "loginRequest";
}

/// Scan a source storefront library; host upserts returned [`crate::ScanBook`] rows.
///
/// Params: [`crate::ScanParams`]. Result: [`crate::ScanPage`].
pub mod scan {
    /// Wire method name `"scan"`.
    pub const NAME: &str = "scan";
}

/// Download/decrypt one title into the host cache directory.
///
/// Params: [`crate::FetchTitleParams`]. Result: [`crate::PlainFetch`].
pub mod fetch_title {
    /// Wire method name `"fetchTitle"`.
    pub const NAME: &str = "fetchTitle";
}

/// Search a storefront catalog for purchase / discovery UIs.
///
/// Params: [`crate::SearchCatalogParams`]. Result: list of [`crate::CatalogHit`].
pub mod search_catalog {
    /// Wire method name `"searchCatalog"`.
    pub const NAME: &str = "searchCatalog";
}

/// Expand related catalog candidates from a seed title.
///
/// Params: [`crate::ExpandCandidatesParams`]. Result: list of [`crate::CatalogHit`].
pub mod expand_candidates {
    /// Wire method name `"expandCandidates"`.
    pub const NAME: &str = "expandCandidates";
}

/// Resolve a purchase URL / price hint for a catalog product.
///
/// Params: [`crate::PurchaseHintParams`]. Result: [`crate::PurchaseHint`].
pub mod purchase_hint {
    /// Wire method name `"purchaseHint"`.
    pub const NAME: &str = "purchaseHint";
}

/// Resolve purchase URLs / price hints for several catalog products at once.
///
/// Params: [`crate::PurchaseHintsParams`]. Result: [`crate::PurchaseHintsResult`].
pub mod purchase_hints {
    /// Wire method name `"purchaseHints"`.
    pub const NAME: &str = "purchaseHints";
}

/// Report the audio quality one account would download for several titles.
///
/// Params: [`crate::QualityOffersParams`]. Result: [`crate::QualityOffersResult`].
pub mod quality_offers {
    /// Wire method name `"qualityOffers"`.
    pub const NAME: &str = "qualityOffers";
}

/// List the books of one series by the store's own series id.
///
/// Params: [`crate::ListSeriesParams`]. Result: [`crate::EntityListing`].
pub mod list_series {
    /// Wire method name `"listSeries"`.
    pub const NAME: &str = "listSeries";
}

/// List the books of one contributor by the store's own contributor id.
///
/// Params: [`crate::ListContributorParams`]. Result: [`crate::EntityListing`].
pub mod list_contributor {
    /// Wire method name `"listContributor"`.
    pub const NAME: &str = "listContributor";
}

/// List the feeds (ranked book lists) a storefront offers.
///
/// Result: [`crate::FeedList`].
pub mod list_feeds {
    /// Wire method name `"listFeeds"`.
    pub const NAME: &str = "listFeeds";
}

/// Read one page of one storefront feed, in list order.
///
/// Params: [`crate::ReadFeedParams`]. Result: [`crate::FeedPage`].
pub mod read_feed {
    /// Wire method name `"readFeed"`.
    pub const NAME: &str = "readFeed";
}

/// Read an account holder's own state on a storefront (position, finished
/// flag, ratings, review) for some titles or the changes since a token.
///
/// Params: [`crate::ReadPersonalStateParams`]. Result:
/// [`crate::ReadPersonalStateResult`].
pub mod read_personal_state {
    /// Wire method name `"readPersonalState"`.
    pub const NAME: &str = "readPersonalState";
}

/// Save an account holder's own state on a storefront.
///
/// Params: [`crate::WritePersonalStateParams`]. Result:
/// [`crate::WritePersonalStateResult`].
pub mod write_personal_state {
    /// Wire method name `"writePersonalState"`.
    pub const NAME: &str = "writePersonalState";
}

/// List the titles an account holder wants to read on a storefront.
///
/// Params: [`crate::ListWantedTitlesParams`]. Result:
/// [`crate::WantedTitles`].
pub mod list_wanted_titles {
    /// Wire method name `"listWantedTitles"`.
    pub const NAME: &str = "listWantedTitles";
}

/// List a show's episodes, newest first, and say when to look again.
///
/// Params: [`crate::ListEpisodesParams`]. Result: [`crate::EpisodePage`].
pub mod list_episodes {
    /// Wire method name `"listEpisodes"`.
    pub const NAME: &str = "listEpisodes";
}

/// Refresh one account's sign-in ahead of its expiry.
///
/// Params: [`crate::RefreshCredentialsParams`]. Result:
/// [`crate::RefreshCredentialsResult`].
pub mod refresh_credentials {
    /// Wire method name `"refreshCredentials"`.
    pub const NAME: &str = "refreshCredentials";
}

/// List current storefront deals / promotions.
///
/// Params: [`crate::ListDealsParams`].
pub mod list_deals {
    /// Wire method name `"listDeals"`.
    pub const NAME: &str = "listDeals";
}

/// List source accounts known to the guest (host usually prefers DB rows).
///
pub mod list_accounts {
    /// Wire method name `"listAccounts"`.
    pub const NAME: &str = "listAccounts";
}

/// Fetch rich catalog detail for one product id.
///
/// Params: [`crate::CatalogDetailParams`]. Result: [`crate::CatalogHit`].
pub mod catalog_detail {
    /// Wire method name `"catalogDetail"`.
    pub const NAME: &str = "catalogDetail";
}

/// Undo store-side state for one account before the host deletes its
/// stored credentials (for example, deregister the login device).
///
/// Params: [`crate::RevokeAccountParams`]. Result: none. Best effort: the host
/// revokes the account whether or not the guest succeeds.
pub mod revoke_account {
    /// Wire method name `"revokeAccount"`.
    pub const NAME: &str = "revokeAccount";
}

/// Put a small object (cover/sidecar) into an output destination.
///
/// Typed Cap'n Proto `Destination.put` ([`crate::Destination::put`]).
pub mod put {
    /// Wire method name `"put"`.
    pub const NAME: &str = "put";
}

/// Read a small object from an output destination.
///
/// Typed Cap'n Proto `Destination.get` ([`crate::Destination::get`]).
pub mod get {
    /// Wire method name `"get"`.
    pub const NAME: &str = "get";
}

/// Test whether an object key exists in an output destination.
///
/// Wire name kept for consent grants; guests implement existence via
/// [`crate::Destination::head`] (`None` means the key is missing).
pub mod exists {
    /// Wire method name `"exists"`.
    pub const NAME: &str = "exists";
}

/// List object keys under a prefix in an output destination.
///
/// Typed Cap'n Proto `Destination.list` ([`crate::Destination::list`]).
pub mod list {
    /// Wire method name `"list"`.
    pub const NAME: &str = "list";
}

/// Copy an object within an output destination.
///
/// Typed Cap'n Proto `Destination.copy` ([`crate::Destination::copy`]).
pub mod copy {
    /// Wire method name `"copy"`.
    pub const NAME: &str = "copy";
}

/// Delete an object key from an output destination.
///
/// Typed Cap'n Proto `Destination.delete` ([`crate::Destination::delete`]).
pub mod delete {
    /// Wire method name `"delete"`.
    pub const NAME: &str = "delete";
}

/// Flat `UPPER_SNAKE` aliases matching historical `protocol::methods` usage.
///
/// Prefer the namespaced modules (`login_start::NAME`) in new code; these
/// constants remain for call sites that imported a single `methods` prelude.
pub mod names {
    /// Alias of [`super::authenticate_user::NAME`] (`"authenticateUser"`).
    pub use super::authenticate_user::NAME as AUTHENTICATE_USER;
    /// Alias of [`super::catalog_detail::NAME`] (`"catalogDetail"`).
    pub use super::catalog_detail::NAME as CATALOG_DETAIL;
    /// Alias of [`super::clients::NAME`] (`"clients"`).
    pub use super::clients::NAME as CLIENTS;
    /// Alias of [`super::copy::NAME`] (`"copy"`).
    pub use super::copy::NAME as COPY;
    /// Alias of [`super::delete::NAME`] (`"delete"`).
    pub use super::delete::NAME as DELETE;
    /// Alias of [`super::describe::NAME`] (`"describe"`).
    pub use super::describe::NAME as DESCRIBE;
    /// Alias of [`super::diagnose::NAME`] (`"diagnose"`).
    pub use super::diagnose::NAME as DIAGNOSE;
    /// Alias of [`super::event::NAME`] (`"event"`).
    pub use super::event::NAME as EVENT;
    /// Alias of [`super::exists::NAME`] (`"exists"`).
    pub use super::exists::NAME as EXISTS;
    /// Alias of [`super::expand_candidates::NAME`] (`"expandCandidates"`).
    pub use super::expand_candidates::NAME as EXPAND_CANDIDATES;
    /// Alias of [`super::fetch_title::NAME`] (`"fetchTitle"`).
    pub use super::fetch_title::NAME as FETCH_TITLE;
    /// Alias of [`super::get::NAME`] (`"get"`).
    pub use super::get::NAME as GET;
    /// Alias of [`super::health::NAME`] (`"health"`).
    pub use super::health::NAME as HEALTH;
    /// Alias of [`super::invoke::NAME`] (`"invoke"`).
    pub use super::invoke::NAME as INVOKE;
    /// Alias of [`super::list::NAME`] (`"list"`).
    pub use super::list::NAME as LIST;
    /// Alias of [`super::list_accounts::NAME`] (`"listAccounts"`).
    pub use super::list_accounts::NAME as LIST_ACCOUNTS;
    /// Alias of [`super::list_contributor::NAME`] (`"listContributor"`).
    pub use super::list_contributor::NAME as LIST_CONTRIBUTOR;
    /// Alias of [`super::list_deals::NAME`] (`"listDeals"`).
    pub use super::list_deals::NAME as LIST_DEALS;
    /// Alias of [`super::list_episodes::NAME`] (`"listEpisodes"`).
    pub use super::list_episodes::NAME as LIST_EPISODES;
    /// Alias of [`super::list_feeds::NAME`] (`"listFeeds"`).
    pub use super::list_feeds::NAME as LIST_FEEDS;
    /// Alias of [`super::list_series::NAME`] (`"listSeries"`).
    pub use super::list_series::NAME as LIST_SERIES;
    /// Alias of [`super::list_wanted_titles::NAME`] (`"listWantedTitles"`).
    pub use super::list_wanted_titles::NAME as LIST_WANTED_TITLES;
    /// Alias of [`super::listening_sessions::NAME`] (`"listeningSessions"`).
    pub use super::listening_sessions::NAME as LISTENING_SESSIONS;
    /// Alias of [`super::login::NAME`] (`"login"`).
    pub use super::login::NAME as LOGIN;
    /// Alias of [`super::login_complete::NAME`] (`"loginComplete"`).
    pub use super::login_complete::NAME as LOGIN_COMPLETE;
    /// Alias of [`super::login_request::NAME`] (`"loginRequest"`).
    pub use super::login_request::NAME as LOGIN_REQUEST;
    /// Alias of [`super::login_start::NAME`] (`"loginStart"`).
    pub use super::login_start::NAME as LOGIN_START;
    /// Alias of [`super::poll_events::NAME`] (`"pollEvents"`).
    pub use super::poll_events::NAME as EVENT_POLL;
    /// Alias of [`super::publish::NAME`] (`"publish"`).
    pub use super::publish::NAME as PUBLISH;
    /// Alias of [`super::purchase_hint::NAME`] (`"purchaseHint"`).
    pub use super::purchase_hint::NAME as PURCHASE_HINT;
    /// Alias of [`super::purchase_hints::NAME`] (`"purchaseHints"`).
    pub use super::purchase_hints::NAME as PURCHASE_HINTS;
    /// Alias of [`super::put::NAME`] (`"put"`).
    pub use super::put::NAME as PUT;
    /// Alias of [`super::quality_offers::NAME`] (`"qualityOffers"`).
    pub use super::quality_offers::NAME as QUALITY_OFFERS;
    /// Alias of [`super::read_feed::NAME`] (`"readFeed"`).
    pub use super::read_feed::NAME as READ_FEED;
    /// Alias of [`super::read_personal_state::NAME`] (`"readPersonalState"`).
    pub use super::read_personal_state::NAME as READ_PERSONAL_STATE;
    /// Alias of [`super::refresh_credentials::NAME`] (`"refreshCredentials"`).
    pub use super::refresh_credentials::NAME as REFRESH_CREDENTIALS;
    /// Alias of [`super::revoke_account::NAME`] (`"revokeAccount"`).
    pub use super::revoke_account::NAME as REVOKE_ACCOUNT;
    /// Alias of [`super::scan::NAME`] (`"scan"`).
    pub use super::scan::NAME as SCAN;
    /// Alias of [`super::scan_library::NAME`] (`"scanLibrary"`).
    pub use super::scan_library::NAME as SCAN_LIBRARY;
    /// Alias of [`super::search_catalog::NAME`] (`"searchCatalog"`).
    pub use super::search_catalog::NAME as SEARCH_CATALOG;
    /// Alias of [`super::shutdown::NAME`] (`"shutdown"`).
    pub use super::shutdown::NAME as SHUTDOWN;
    /// Alias of [`super::start::NAME`] (`"start"`).
    pub use super::start::NAME as START;
    /// Alias of [`super::stop::NAME`] (`"stop"`).
    pub use super::stop::NAME as STOP;
    /// Alias of [`super::sync_listening::NAME`] (`"syncListening"`).
    pub use super::sync_listening::NAME as SYNC_LISTENING;
    /// Alias of [`super::write_personal_state::NAME`] (`"writePersonalState"`).
    pub use super::write_personal_state::NAME as WRITE_PERSONAL_STATE;
}
