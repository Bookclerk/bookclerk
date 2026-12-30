//! Unreleased host schema ops; this ordered list is the source of truth.

use super::MigrationOp;

/// Live unreleased host schema (one BookclerkSQL statement per op).
pub const UNRELEASED_OPS: &[MigrationOp] = &[
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS accounts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        label TEXT,
        scan_enabled INTEGER NOT NULL DEFAULT 1,
        source TEXT NOT NULL,
        connection_status TEXT NOT NULL DEFAULT 'active',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(plugin_key, account_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_accounts_account_id ON accounts(account_id)",
    ),
    // Where each account's storefront scan stands (`store::scan_state`): the
    // opaque sync token the plugin returned at the end of its last pass, the
    // cursor and token of a pass that stopped part way (so the scan job
    // resumes there), when the last complete pass ended (a full pass is
    // forced once that is older than the full-pass interval), and the id of
    // the pass in progress, which each page stamps on the holdings it lists
    // (`holdings.seen_pass`). The quality-upgrade check keeps its place in
    // the account's holdings here too: the holding id it continues after
    // (empty to start over) and when it last ran (`store::quality_checks`).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_scan_state (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        sync_token TEXT NOT NULL DEFAULT '',
        resume_cursor TEXT NOT NULL DEFAULT '',
        resume_token TEXT NOT NULL DEFAULT '',
        last_complete_at TEXT,
        pass_id TEXT NOT NULL DEFAULT '',
        quality_cursor TEXT NOT NULL DEFAULT '',
        quality_checked_at TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS ignored_titles (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        product_id TEXT NOT NULL,
        reason TEXT,
        created_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, product_id),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS saved_filters (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL UNIQUE,
        query TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS users (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        role TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'active',
        display_name TEXT,
        login_name TEXT,
        email TEXT,
        password_hash TEXT,
        security_version INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        last_seen_at TEXT,
        avatar_source TEXT,
        totp_enabled INTEGER NOT NULL DEFAULT 0,
        email_verified_at TEXT
    )",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_users_role ON users(role)"),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_users_status ON users(status)"),
    MigrationOp::Schema(
        r"CREATE UNIQUE INDEX IF NOT EXISTS idx_users_login_name ON users(login_name)",
    ),
    MigrationOp::Schema(r"CREATE UNIQUE INDEX IF NOT EXISTS idx_users_email ON users(email)"),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS portal_identities (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        provider TEXT NOT NULL,
        external_user_id TEXT NOT NULL,
        label TEXT,
        user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        picture_url TEXT,
        UNIQUE(provider, external_user_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_portal_identities_user ON portal_identities(user_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS claim_tickets (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        token_hash TEXT NOT NULL UNIQUE,
        identity_id INTEGER,
        expires_at TEXT NOT NULL,
        redeemed_at TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        emailed_to TEXT,
        FOREIGN KEY(identity_id) REFERENCES portal_identities(id) ON DELETE SET NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_claim_tickets_identity ON claim_tickets(identity_id)",
    ),
    // A user's sessions. `kind` is `browser` for a cookie session and
    // `client` for a clerk sign-in (a library card a clerk holds
    // and sends as `Authorization: Bookclerk-Clerk`). A token only works in
    // the place its kind belongs, so a library card is never a cookie.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS portal_sessions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        token_hash TEXT NOT NULL UNIQUE,
        identity_id INTEGER NOT NULL,
        expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL,
        user_agent TEXT,
        device_type TEXT,
        client_label TEXT,
        last_used_at TEXT,
        kind TEXT NOT NULL DEFAULT 'browser' CHECK (kind IN ('browser', 'clerk', 'player', 'person_sync')),
        FOREIGN KEY(identity_id) REFERENCES portal_identities(id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS operator_sessions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        token_hash TEXT NOT NULL UNIQUE,
        expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL,
        last_used_at TEXT,
        elevated_from_user_id INTEGER,
        impersonating_user_id INTEGER,
        user_agent TEXT,
        device_type TEXT,
        client_label TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS security_audit_events (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        at TEXT NOT NULL,
        actor TEXT NOT NULL,
        action TEXT NOT NULL,
        detail_json TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_security_audit_at ON security_audit_events(at)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_links (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        identity_id INTEGER NOT NULL,
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        source TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE(identity_id, plugin_key, account_id),
        FOREIGN KEY(identity_id) REFERENCES portal_identities(id) ON DELETE CASCADE,
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_account_links_account ON account_links(plugin_key, account_id)",
    ),
    MigrationOp::Schema(
        r"CREATE UNIQUE INDEX IF NOT EXISTS idx_account_links_account_exclusive ON account_links(plugin_key, account_id)",
    ),
    // One Member's overrides of the library's default member controls
    // (`control_plane::member_controls`): JSON with only the controls that
    // differ from the default. No row means the Member follows the
    // default for every control.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS patron_controls (
        user_id INTEGER PRIMARY KEY,
        controls_json TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    )",
    ),
    // What one patron shows the other patrons of themselves
    // (`store::patron_places`): `places` is their place in a book both
    // play, `stats` their listening on the Stats page. No row means they
    // show both. Hiding is mutual: a patron who hides one sees nobody
    // else's either.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS patron_sharing (
        user_id INTEGER PRIMARY KEY,
        places INTEGER NOT NULL DEFAULT 1 CHECK (places IN (0, 1)),
        reviews INTEGER NOT NULL DEFAULT 1 CHECK (reviews IN (0, 1)),
        stats INTEGER NOT NULL DEFAULT 1 CHECK (stats IN (0, 1)),
        updated_at TEXT NOT NULL,
        FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    )",
    ),
    // One Administrator's overrides of the library's default Administrator
    // switches (`control_plane::admin_controls`), set by an Owner or the
    // operator: JSON with only the switches that differ from the default.
    // No row means the Administrator follows the default for every switch.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS admin_controls (
        user_id INTEGER PRIMARY KEY,
        controls_json TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    )",
    ),
    // A Member's own patron scope (`crate::patron_scope`). No row means
    // the Member follows the library's default scope document.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS patron_scopes (
        user_id INTEGER PRIMARY KEY,
        scope_json TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    )",
    ),
    // The include and exclude values of a patron scope as rows, keyed by
    // the content id of the value set (`crate::WorkScope::key_set_id`), so
    // the Library filter joins them with a fixed number of binds whatever
    // the rule count. Rows are written once per value set and never change.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS patron_scope_keys (
        scope_hash TEXT NOT NULL,
        effect TEXT NOT NULL CHECK (effect IN ('include', 'exclude')),
        facet TEXT NOT NULL,
        key TEXT NOT NULL,
        PRIMARY KEY (scope_hash, effect, facet, key)
    )",
    ),
    // Where a store account travelled with its person: `sent` to a branch
    // (`peer = node:<node_id>`) or `received` from a library this install
    // joined (`peer = link:<library_id>`). Read to disconnect an account
    // everywhere and to keep a single-keeper login in step.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_shares (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        peer TEXT NOT NULL,
        direction TEXT NOT NULL CHECK (direction IN ('sent', 'received')),
        shared_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, peer, direction),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // The library data model (docs/adr/library-data-model.md): FRBR works,
    // expressions and editions (manifestations), the store listings that
    // sell editions and the holdings that own listings. The CHECK lists are
    // the stored spellings of `bookclerk_resolve::kinds`
    // (`library_model_checks_match_the_resolver_enums`).
    //
    // `vouched` on a work, an identifier or a store listing is 0 while only
    // outside word says it (a patron, their own branch, another library)
    // and 1 once the library's own word does. Outside word never changes a
    // vouched row, and a book only counts as owned past a reading limit
    // through a vouched listing of a vouched work.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS works (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('book', 'podcast')),
        title TEXT NOT NULL,
        match_key TEXT NOT NULL DEFAULT '',
        parent_work_id TEXT REFERENCES works(id) ON DELETE SET NULL,
        description TEXT,
        subjects TEXT,
        categories TEXT,
        cover_url TEXT,
        text_version TEXT,
        vouched INTEGER NOT NULL DEFAULT 1 CHECK (vouched IN (0, 1)),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    // A work's description, subjects or categories too wide for one cell,
    // or for the work's row to fit one reply, on the database plugin, cut
    // into pieces joined again in `seq` order. Every piece carries its
    // text's piece count (`parts`). The pieces go in first under a new
    // `version`; the work's row then names that version (`text_version`,
    // the text's own column empty), and the batch that renames it drops
    // the pieces it no longer names.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS work_text_parts (
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        version TEXT NOT NULL,
        field TEXT NOT NULL CHECK (field IN ('description', 'subjects', 'categories')),
        seq INTEGER NOT NULL,
        parts INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (work_id, version, field, seq)
    )",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_works_match ON works(match_key)"),
    // `id` second, so a walk over top-level works (`parent_work_id IS NULL`
    // in id order, a page at a time) reads the index in order instead of
    // sorting every top-level work for each page.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_works_parent ON works(parent_work_id, id)",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_works_title ON works(title)"),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS work_identifiers (
        scheme TEXT NOT NULL CHECK (scheme IN ('isbn', 'asin', 'openlibrary_edition', 'openlibrary_work', 'hardcover_book', 'hardcover_edition', 'catalog_edition', 'catalog_work', 'source_edition', 'source_work')),
        value TEXT NOT NULL,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        vouched INTEGER NOT NULL DEFAULT 1 CHECK (vouched IN (0, 1)),
        created_at TEXT NOT NULL,
        PRIMARY KEY (scheme, value)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_work_identifiers_work ON work_identifiers(work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS expressions (
        id TEXT PRIMARY KEY,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('text', 'narration', 'dramatisation', 'graphic', 'original_audio')),
        language TEXT,
        abridgement TEXT NOT NULL CHECK (abridgement IN ('unknown', 'unabridged', 'abridged')),
        credit_key TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_expressions_work ON expressions(work_id)"),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS editions (
        id TEXT PRIMARY KEY,
        expression_id TEXT NOT NULL REFERENCES expressions(id) ON DELETE CASCADE,
        media_kind TEXT NOT NULL CHECK (media_kind IN ('audio', 'ebook', 'print')),
        title TEXT NOT NULL,
        subtitle TEXT,
        published_at TEXT,
        duration_minutes INTEGER,
        cover_url TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        enrich_source TEXT,
        enrich_confidence REAL,
        enrich_updated_at TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_editions_expression ON editions(expression_id)",
    ),
    // `strong_key` is set for strong schemes only; NULLs never conflict, so
    // a strong identifier names one edition while a weak one (an ISBN) can
    // sit on several.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_identifiers (
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        scheme TEXT NOT NULL CHECK (scheme IN ('isbn', 'asin', 'openlibrary_edition', 'openlibrary_work', 'hardcover_book', 'hardcover_edition', 'catalog_edition', 'catalog_work', 'source_edition', 'source_work')),
        value TEXT NOT NULL,
        marketplace TEXT NOT NULL DEFAULT '',
        strength TEXT NOT NULL CHECK (strength IN ('strong', 'weak')),
        strong_key TEXT UNIQUE,
        vouched INTEGER NOT NULL DEFAULT 1 CHECK (vouched IN (0, 1)),
        created_at TEXT NOT NULL,
        PRIMARY KEY (edition_id, scheme, value, marketplace)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_identifiers_value ON edition_identifiers(scheme, value, marketplace)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS contributors (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        sort_name TEXT NOT NULL,
        name_key TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    // A cleaned name is not an identity: two people may share one. It stays
    // indexed for search and for the shared-work join.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_contributors_name_key ON contributors(name_key)",
    ),
    // A store's own id for a contributor (an Audible author ASIN, an Open
    // Library author key): each names one contributor, and a contributor
    // may carry several (stores list duplicates). See
    // docs/adr/entity-identity.md.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS contributor_identifiers (
        contributor_id TEXT NOT NULL REFERENCES contributors(id) ON DELETE CASCADE,
        scheme TEXT NOT NULL,
        marketplace TEXT NOT NULL DEFAULT '',
        value TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (scheme, marketplace, value)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_contributor_identifiers_contributor ON contributor_identifiers(contributor_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS credits (
        target_kind TEXT NOT NULL CHECK (target_kind IN ('work', 'expression', 'edition')),
        target_id TEXT NOT NULL,
        contributor_id TEXT NOT NULL REFERENCES contributors(id) ON DELETE CASCADE,
        role TEXT NOT NULL CHECK (role IN ('author', 'narrator', 'translator', 'editor', 'illustrator', 'publisher', 'host', 'cast', 'adaptor')),
        position INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        PRIMARY KEY (target_kind, target_id, contributor_id, role)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_credits_contributor ON credits(contributor_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS series (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        name_key TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_series_name_key ON series(name_key)"),
    // A store's own id for a series (an Audible series ASIN): each names
    // one series, as `contributor_identifiers` does for people.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS series_identifiers (
        series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
        scheme TEXT NOT NULL,
        marketplace TEXT NOT NULL DEFAULT '',
        value TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (scheme, marketplace, value)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_series_identifiers_series ON series_identifiers(series_id)",
    ),
    // Two series, two contributors or two works found to be one: what the
    // loser had moved to the survivor and the loser row was deleted.
    // An id handed out before the merge still opens the survivor's page
    // through this row; a later merge of the survivor re-points it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS entity_merges (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('series', 'contributor', 'work')),
        loser_id TEXT NOT NULL,
        survivor_id TEXT NOT NULL,
        merged_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_entity_merges_loser ON entity_merges(kind, loser_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_entity_merges_survivor ON entity_merges(kind, survivor_id)",
    ),
    // `language` is that of the recordings the series belongs to: the
    // series a publisher gives its translations is not the original's.
    // '' when the store named none.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS series_entries (
        series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        language TEXT NOT NULL DEFAULT '',
        position TEXT,
        sort_position REAL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (series_id, work_id, language)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_series_entries_work ON series_entries(work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_listings (
        id TEXT PRIMARY KEY,
        plugin_key TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        product_id TEXT NOT NULL,
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        categories TEXT,
        subtitle TEXT,
        authors TEXT,
        narrators TEXT,
        series TEXT,
        series_index TEXT,
        series_product_id TEXT,
        description TEXT,
        publisher TEXT,
        published_at TEXT,
        length_minutes INTEGER,
        language TEXT,
        cover_url TEXT,
        url TEXT,
        rating_overall REAL,
        rating_count INTEGER,
        is_abridged INTEGER,
        is_explicit INTEGER,
        vouched INTEGER NOT NULL DEFAULT 1 CHECK (vouched IN (0, 1)),
        observed_at TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(plugin_key, marketplace, product_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_store_listings_edition ON store_listings(edition_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_store_listings_observed ON store_listings(observed_at)",
    ),
    // What a listing costs, per audience: `non_member` is what someone
    // without an account at the store pays, `member` what a member or
    // subscriber pays. One row per listing and audience, refreshed in place.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listing_offers (
        listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        audience TEXT NOT NULL CHECK (audience IN ('non_member', 'member')),
        price_cents INTEGER,
        price_label TEXT,
        currency TEXT,
        regular_price_cents INTEGER,
        regular_price_label TEXT,
        sale_ends_at TEXT,
        credit_price INTEGER,
        credit_sale TEXT NOT NULL DEFAULT 'unknown' CHECK (credit_sale IN ('unknown', 'accepted', 'refused')),
        observed_at TEXT NOT NULL,
        PRIMARY KEY (listing_id, audience)
    )",
    ),
    // What a listing used to cost (docs/adr/store-prices.md): one row per
    // stretch in which its price did not change. `last_seen_at` is written
    // at most once an hour.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listing_price_history (
        listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        audience TEXT NOT NULL CHECK (audience IN ('non_member', 'member')),
        first_seen_at TEXT NOT NULL,
        last_seen_at TEXT NOT NULL,
        price_cents INTEGER,
        currency TEXT,
        regular_price_cents INTEGER,
        credit_price INTEGER,
        PRIMARY KEY (listing_id, audience, first_seen_at)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_listing_price_history_seen ON listing_price_history(last_seen_at)",
    ),
    // An Administrator's decision the resolver obeys: pin a listing to an
    // edition, or keep the work matcher away from a work it split.
    // `revision` is new with every write of the row, so the events a pin
    // publishes are told apart from an earlier pin to the same edition.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS resolution_overrides (
        subject_kind TEXT NOT NULL CHECK (subject_kind IN ('listing', 'work')),
        subject_id TEXT NOT NULL,
        action TEXT NOT NULL CHECK (action IN ('pin_edition', 'isolate')),
        target_id TEXT,
        created_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        revision TEXT NOT NULL DEFAULT '',
        PRIMARY KEY (subject_kind, subject_id)
    )",
    ),
    // What the resolver could not decide, for an Administrator: the
    // conflict's kind and the JSON array of edition or work ids involved.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS resolution_conflicts (
        listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('strong_identifiers', 'work_identifiers', 'ambiguous_work', 'work_kind_mismatch')),
        subject_ids TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (listing_id, kind, subject_ids)
    )",
    ),
    // One user's own state for a work (docs/adr/library-data-model.md):
    // finished flag, ratings and tags. Members who share a storefront
    // account each keep their own. `finished_changed_at` and
    // `ratings_changed_at` are when those fields were last written, or the
    // store's own change time for a value the store sync pulled (its
    // last-writer-wins order); `NULL` until first written.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS user_title_state (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        is_finished INTEGER NOT NULL DEFAULT 0,
        rating_overall REAL,
        rating_performance REAL,
        rating_story REAL,
        tags TEXT,
        updated_at TEXT NOT NULL,
        finished_changed_at TEXT,
        ratings_changed_at TEXT,
        reading_status TEXT CHECK (reading_status IN ('want_to_read', 'reading', 'read', 'did_not_finish')),
        reading_status_changed_at TEXT,
        started_on TEXT,
        finished_on TEXT,
        reading_dates_changed_at TEXT,
        PRIMARY KEY (user_id, work_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_user_title_state_work ON user_title_state(work_id)",
    ),
    // A series or person one person follows
    // (docs/internals/discovery.md#follows), keyed by their Discover
    // subject (`operator`, `user:<id>`, `portal:<id>`); `identity_id` is the
    // portal identity a series follow wishes as. `notify` sends them a
    // notification when a new title appears; `wish_track` (series only)
    // keeps wishing for every entry of that recording track, and
    // `wish_backlog_since` is when that started, until the entries the
    // series had then are wished for. Titles first listed after `seen_at`
    // are new.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS patron_follows (
        subject_key TEXT NOT NULL,
        identity_id INTEGER,
        entity_kind TEXT NOT NULL CHECK (entity_kind IN ('series', 'person')),
        entity_id TEXT NOT NULL,
        notify INTEGER NOT NULL DEFAULT 1,
        wish_track TEXT,
        wish_backlog_since TEXT,
        seen_at TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (subject_key, entity_kind, entity_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_patron_follows_entity ON patron_follows(entity_kind, entity_id)",
    ),
    // A person's own state that follows them across linked libraries
    // (docs/adr/person-state.md, `store::person_records`). `person_links`
    // binds each link the state goes over to one local user
    // (`library:<id>` on a branch, `node:<id>` on a library), with how far
    // this side has pulled the other's records, when every record was
    // last queued on it again (the daily reconcile) and, for a library
    // card's link, when the clerk last exchanged records on it (to the
    // hour; a card unused for 30 days is let go), and when the two sides
    // last traded Discover feeds on it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_links (
        link_id TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        pulled_after INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        reconciled_at TEXT NOT NULL DEFAULT '',
        seen_at TEXT NOT NULL DEFAULT '',
        feed_at TEXT NOT NULL DEFAULT ''
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_links_user ON person_links(user_id)",
    ),
    // The newest version of each record held for a person: `version` is
    // the sortable hybrid logical clock, `body` the record as JSON,
    // `target` the local row it applied to, `via_link` the link it came
    // over (empty for a local write) and `applied` 0 while it waits for
    // its row, 1 once written, 2 when known but not carried into a row.
    // The `applied_*` columns keep the version last written onto a local
    // row (its version, body, row and link), apart from a newer version
    // that waits or is not carried, so leaving a link can still undo what
    // it wrote; NULL when none was written. `tombstone` is 1 for a record
    // with no state (a removal), swept 180 days after its last write.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_records (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('progress', 'bookmark', 'title_state', 'review', 'follow', 'exclusion', 'wish', 'held', 'notified')),
        record_key TEXT NOT NULL,
        version TEXT NOT NULL,
        body TEXT NOT NULL,
        target TEXT,
        via_link TEXT NOT NULL DEFAULT '',
        applied INTEGER NOT NULL DEFAULT 0 CHECK (applied IN (0, 1, 2)),
        updated_at TEXT NOT NULL,
        waited_at TEXT NOT NULL DEFAULT '',
        applied_version TEXT,
        applied_body TEXT,
        applied_target TEXT,
        applied_via TEXT,
        tombstone INTEGER NOT NULL DEFAULT 0 CHECK (tombstone IN (0, 1)),
        PRIMARY KEY (user_id, kind, record_key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_records_target ON person_records(user_id, kind, target)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_records_waiting ON person_records(applied, waited_at, version)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_records_applied ON person_records(applied, version)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_records_via ON person_records(via_link)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_records_applied_via ON person_records(applied_via)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_records_tombstone ON person_records(tombstone, updated_at)",
    ),
    // Records waiting to go out on one link, written with the record.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_outbox (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        link_id TEXT NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        record_key TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_outbox_link ON person_outbox(link_id, id)",
    ),
    // Local writes to a linked person's state not yet turned into records.
    // `split_with` is set for a row a work split wrote or renamed, to the
    // other of its two works: the row fills in for a record no library has
    // yet, and never replaces one. Empty for the person's own write.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_changes (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        local_ref TEXT NOT NULL,
        changed_at TEXT NOT NULL,
        token TEXT NOT NULL DEFAULT '',
        split_with TEXT NOT NULL DEFAULT '',
        PRIMARY KEY (user_id, kind, local_ref)
    )",
    ),
    // Works a person holds on store accounts linked to them in another of
    // their libraries, as that library's held records said: taste
    // evidence for Discover here, never a holding.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_held_works (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (user_id, work_id)
    )",
    ),
    // The works a follow's new-title notice named for a person, here or
    // in another of their libraries: a library skips a notice another
    // already sent, so the person hears of a title once.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_notified_works (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (user_id, work_id)
    )",
    ),
    // The global catalog id of a local work, edition, series or
    // contributor (docs/adr/global-catalog.md), once the catalog assigned
    // one: the `catalog_id` slot of the data model, kept beside the rows.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS entity_catalog_ids (
        target_kind TEXT NOT NULL CHECK (target_kind IN ('work', 'edition', 'series', 'contributor')),
        target_id TEXT NOT NULL,
        catalog_id TEXT NOT NULL UNIQUE,
        created_at TEXT NOT NULL,
        PRIMARY KEY (target_kind, target_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listening_progress (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        identity_id INTEGER,
        provider TEXT NOT NULL,
        external_user_id TEXT NOT NULL,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        edition_id TEXT REFERENCES editions(id) ON DELETE SET NULL,
        external_item_id TEXT NOT NULL,
        progress REAL,
        current_time_seconds REAL,
        duration_seconds REAL,
        is_finished INTEGER NOT NULL DEFAULT 0,
        last_listened_at TEXT,
        updated_at TEXT NOT NULL,
        UNIQUE(provider, external_user_id, external_item_id),
        FOREIGN KEY(identity_id) REFERENCES portal_identities(id) ON DELETE SET NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_listening_work ON listening_progress(work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_listening_identity ON listening_progress(identity_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_listening_user ON listening_progress(provider, external_user_id)",
    ),
    // A wish names the work it is for; the title, authors and identifiers
    // live on the work and on the wish's storefront sources, never copied
    // here. `edition_id` is set when the wish named an edition the library
    // knows.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS title_requests (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        uuid TEXT NOT NULL UNIQUE,
        identity_id INTEGER,
        work_id TEXT NOT NULL REFERENCES works(id),
        edition_id TEXT REFERENCES editions(id) ON DELETE SET NULL,
        notes TEXT,
        status TEXT NOT NULL DEFAULT 'open',
        preferred_source TEXT,
        resolved_edition_id TEXT,
        cover_url TEXT,
        named_as TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        FOREIGN KEY(identity_id) REFERENCES portal_identities(id) ON DELETE SET NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_title_requests_status_created ON title_requests(status, created_at)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_title_requests_identity ON title_requests(identity_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_title_requests_work ON title_requests(work_id, status)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_title_requests_identity_status ON title_requests(identity_id, status)",
    ),
    // Store work waiting for the `intake_drain` job: a wish saved at once
    // with the card's own text, whose store lookups and prices the job does
    // in batches (`store::catalog_intake`).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS catalog_intake (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('wish')),
        subject TEXT NOT NULL,
        payload TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_catalog_intake_created ON catalog_intake(created_at, id)",
    ),
    // What a store says about one of its series or people, keyed by the
    // store's own id for it (`series_identifiers` / `contributor_identifiers`
    // name the entity), and when the `catalog_fill` job last listed it
    // (`store::store_entities`). A row with no `filled_at` is waiting for
    // its first listing.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_entities (
        kind TEXT NOT NULL CHECK (kind IN ('series', 'contributor', 'related')),
        scheme TEXT NOT NULL,
        marketplace TEXT NOT NULL DEFAULT '',
        value TEXT NOT NULL,
        name TEXT,
        description TEXT,
        image_url TEXT,
        page_url TEXT,
        book_count INTEGER,
        found INTEGER NOT NULL DEFAULT 1,
        wanted_at TEXT NOT NULL,
        filled_at TEXT,
        PRIMARY KEY (kind, scheme, marketplace, value)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_store_entities_due ON store_entities(scheme, filled_at, wanted_at)",
    ),
    // The titles a store relates to one of its listings, in the store's
    // order, as the `catalog_fill` job last read them
    // (`store::store_entities`). A pruned listing takes its relations with
    // it; the pool prune also drops any a backend's cascade left behind.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listing_relations (
        from_listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('related')),
        to_listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        rank INTEGER NOT NULL,
        observed_at TEXT NOT NULL,
        PRIMARY KEY (from_listing_id, kind, to_listing_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_listing_relations_to ON listing_relations(to_listing_id)",
    ),
    // Listing calls the `catalog_fill` job made to one store on one UTC day,
    // held to `discovery.catalog_fill_daily_calls`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS catalog_fill_calls (
        scheme TEXT NOT NULL,
        day TEXT NOT NULL,
        calls INTEGER NOT NULL,
        PRIMARY KEY (scheme, day)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS title_request_sources (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        title_request_id INTEGER NOT NULL,
        source TEXT NOT NULL,
        product_id TEXT NOT NULL,
        title TEXT,
        subtitle TEXT,
        authors TEXT,
        narrators TEXT,
        series TEXT,
        series_index TEXT,
        asin TEXT,
        isbn TEXT,
        description TEXT,
        publisher TEXT,
        length_minutes INTEGER,
        published_at TEXT,
        categories TEXT,
        language TEXT,
        cover_url TEXT,
        url TEXT,
        price_cents INTEGER,
        currency TEXT,
        price_label TEXT,
        list_price_cents INTEGER,
        list_price_label TEXT,
        member_price_cents INTEGER,
        member_price_label TEXT,
        observed_at TEXT,
        listing_id TEXT REFERENCES store_listings(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(title_request_id, source, product_id),
        FOREIGN KEY(title_request_id) REFERENCES title_requests(id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_trs_request ON title_request_sources(title_request_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_trs_listing ON title_request_sources(listing_id)",
    ),
    // Text vectors, the one durable copy (`store::vectors`). A row is the
    // vector of one target in one vector space: `model` names what made it
    // (`@<plugin id>/<model id>`, or `local-hash-v1` for the stand-in) and
    // `revision` is that model's digest of everything that decides its
    // output, so vectors are compared only inside one (`model`, `revision`).
    // `packs` lists the languages the model was loaded for (informational:
    // the revision already covers them). `target_kind` is `work` (the
    // target is a `works.id`) or `text` (the target is the SHA-256 of the
    // embedded text, shared by every candidate with that text);
    // `text_hash` is the SHA-256 of the input, so an unchanged target is
    // not embedded again. `updated_at` is when the vector was written or,
    // for a `text` row, last used: unused ones are pruned by it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS embeddings (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        target_kind TEXT NOT NULL,
        target_id TEXT NOT NULL,
        model TEXT NOT NULL,
        revision TEXT NOT NULL DEFAULT '',
        packs TEXT NOT NULL DEFAULT '',
        dims INTEGER NOT NULL,
        vector BLOB NOT NULL,
        text_hash TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(target_kind, target_id, model, revision)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_embeddings_space ON embeddings(target_kind, model, revision, updated_at)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS user_preferences (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        subject_key TEXT NOT NULL UNIQUE,
        identity_id INTEGER,
        default_view TEXT NOT NULL DEFAULT 'discover',
        disabled_shelves_json TEXT NOT NULL DEFAULT '[]',
        discover_sort TEXT NOT NULL DEFAULT 'relevance',
        discover_sort_dir TEXT NOT NULL DEFAULT 'desc',
        discover_language TEXT,
        discover_excluded_sources_json TEXT NOT NULL DEFAULT '[]',
        theme TEXT NOT NULL DEFAULT 'system',
        taste_chart TEXT NOT NULL DEFAULT 'treemap',
        library_layout TEXT NOT NULL DEFAULT 'shelves',
        store_search_layout TEXT NOT NULL DEFAULT 'covers',
        discover_layout TEXT NOT NULL DEFAULT 'spotlight',
        show_taste_match INTEGER NOT NULL DEFAULT 1,
        updated_at TEXT NOT NULL,
        FOREIGN KEY(identity_id) REFERENCES portal_identities(id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_user_preferences_identity ON user_preferences(identity_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_candidates (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        subject_key TEXT NOT NULL,
        store_key TEXT NOT NULL,
        source TEXT NOT NULL,
        listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        seed_scope TEXT NOT NULL,
        origin TEXT NOT NULL DEFAULT '',
        seed_title TEXT,
        seed_categories TEXT,
        starter_genre TEXT,
        fetched_at TEXT NOT NULL,
        UNIQUE(subject_key, store_key, listing_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_discover_candidates_subject ON discover_candidates(subject_key, store_key)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_discover_candidates_listing ON discover_candidates(listing_id)",
    ),
    // Cached storefront answers. `writer` names the answer readers see: its
    // hits are the `discover_store_call_hits` rows carrying that token.
    // `staged` is the token of a replacement still being written, whose
    // hits no reader sees until one statement makes it the `writer`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_store_calls (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        call_key TEXT NOT NULL UNIQUE,
        source TEXT NOT NULL,
        kind TEXT NOT NULL DEFAULT 'daily',
        fetched_at TEXT NOT NULL,
        writer TEXT NOT NULL DEFAULT '',
        staged TEXT NOT NULL DEFAULT ''
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_discover_store_calls_fetched ON discover_store_calls(fetched_at)",
    ),
    // The listings one cached storefront call answered, in the store's order.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_store_call_hits (
        call_key TEXT NOT NULL REFERENCES discover_store_calls(call_key) ON DELETE CASCADE,
        writer TEXT NOT NULL,
        position INTEGER NOT NULL,
        listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        origin TEXT NOT NULL DEFAULT '',
        rank_hint INTEGER,
        PRIMARY KEY (call_key, writer, position)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_discover_store_call_hits_listing ON discover_store_call_hits(listing_id)",
    ),
    // The ranked lists (feeds) a storefront publishes in one marketplace,
    // as its last `listFeeds` named them (docs/adr/storefront-feeds.md).
    // Each feed's entries are the cached store call `call_key` names, one
    // hit per entry with the feed's rank as its `rank_hint`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_feeds (
        store_key TEXT NOT NULL,
        source TEXT NOT NULL,
        plugin_key TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        feed_id TEXT NOT NULL,
        position INTEGER NOT NULL,
        title TEXT NOT NULL,
        subtitle TEXT,
        kind TEXT NOT NULL,
        attribution_label TEXT NOT NULL,
        attribution_url TEXT,
        refresh_hours INTEGER,
        call_key TEXT NOT NULL,
        listed_at TEXT NOT NULL,
        PRIMARY KEY (store_key, marketplace, feed_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_store_feeds_marketplace ON store_feeds(marketplace)",
    ),
    // When a storefront instance last answered `listFeeds` in one
    // marketplace, so an answer naming no feeds stays fresh too.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_feed_lists (
        store_key TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        listed_at TEXT NOT NULL,
        PRIMARY KEY (store_key, marketplace)
    )",
    ),
    // The print and ebook entries of a store feed, which no store edition
    // matches: each is a work recommendation, placed under its work by
    // the edition lookup (docs/adr/storefront-feeds.md). `isbn` is the
    // entry's ISBN-13; its placement is the `edition_lookups` row.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_feed_works (
        call_key TEXT NOT NULL,
        position INTEGER NOT NULL,
        rank INTEGER NOT NULL,
        isbn TEXT NOT NULL,
        title TEXT NOT NULL,
        authors TEXT,
        PRIMARY KEY (call_key, position)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_store_feed_works_isbn ON store_feed_works(isbn)",
    ),
    // ISBNs waiting for, or answered by, the metadata providers'
    // `editions` lookup: `state` is `queued`, `placed`, `missed` or
    // `failed`, and a row is due again from `retry_at` (RFC 3339 in whole
    // UTC seconds, so it compares as text). `audio_isbns` is
    // space-separated.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_lookups (
        isbn TEXT NOT NULL PRIMARY KEY,
        title TEXT NOT NULL,
        authors TEXT,
        state TEXT NOT NULL,
        attempts INTEGER NOT NULL,
        retry_at TEXT NOT NULL,
        work_id TEXT,
        audio_isbns TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_lookups_retry ON edition_lookups(retry_at)",
    ),
    // What the metadata providers' `passages` answered for each work: a
    // plot summary is embedded into the work's narrative vector
    // (`embeddings`, kind `narrative`) and kept here as `text`, with the
    // page, revision and licence its credit line needs
    // (docs/adr/storefront-feeds.md). `state` is `found`,
    // `none` or `failed`; a row is due again from `retry_at` (RFC 3339 in
    // whole UTC seconds), and a `found` row also once the embedder's
    // model (`model`, `model_revision`) changes.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS work_passages (
        work_id TEXT NOT NULL PRIMARY KEY,
        state TEXT NOT NULL,
        attempts INTEGER NOT NULL,
        retry_at TEXT NOT NULL,
        provider TEXT,
        language TEXT,
        revision TEXT,
        source_url TEXT,
        licence TEXT,
        title TEXT,
        text TEXT,
        model TEXT,
        model_revision TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_work_passages_retry ON work_passages(retry_at)",
    ),
    // When each author or narrator was last looked up with each metadata
    // provider's `person` (docs/internals/discovery.md, *Biographies and
    // pictures*); a provider with no row was never asked. `state` is `queued`, `found`, `none` or `failed`; a row
    // is due again from `retry_at` (RFC 3339 in whole UTC seconds), and
    // `wanted_at` is set while an opened page waits for the lookup.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_lookups (
        contributor_id TEXT NOT NULL,
        provider TEXT NOT NULL,
        state TEXT NOT NULL,
        attempts INTEGER NOT NULL,
        retry_at TEXT NOT NULL,
        wanted_at TEXT,
        PRIMARY KEY (contributor_id, provider)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_person_lookups_retry ON person_lookups(retry_at)",
    ),
    // What each provider answered: a biography, a picture or both, with
    // the credit each is shown with.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_profiles (
        contributor_id TEXT NOT NULL,
        provider TEXT NOT NULL,
        biography TEXT,
        language TEXT,
        biography_source TEXT,
        biography_url TEXT,
        biography_revision TEXT,
        biography_licence TEXT,
        picture_image TEXT,
        picture_source TEXT,
        picture_url TEXT,
        picture_credit TEXT,
        picture_licence TEXT,
        PRIMARY KEY (contributor_id, provider)
    )",
    ),
    // The biographies this library wrote itself, shown before any other.
    // Written by people, so never pruned: after a merge the row keeps the
    // retired id and is found through `entity_merges`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS person_biographies (
        contributor_id TEXT NOT NULL PRIMARY KEY,
        biography TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_feeds (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        subject_key TEXT NOT NULL UNIQUE,
        feed_json TEXT NOT NULL,
        seed_scope TEXT NOT NULL,
        candidates_fetched_at TEXT,
        computed_at TEXT NOT NULL,
        feed_version TEXT,
        feed_parts INTEGER
    )",
    ),
    // A stored feed too wide for one statement or cell of the database
    // plugin, cut into pieces joined again in `seq` order. The pieces go in
    // first under a new `version`; the subject's `discover_feeds` row then
    // names that version and its piece count (its `feed_json` empty), and
    // pieces no row names are dropped after each write.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_feed_parts (
        subject_key TEXT NOT NULL,
        version TEXT NOT NULL,
        seq INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (subject_key, version, seq)
    )",
    ),
    // One subject's stored taste: what their books, listening and wishes say
    // they like, written by each candidate fetch and read by each ranking,
    // so a ranking never reads the whole library. Derived data.
    // `discover_tastes` is only the pointer: it names the subject's active
    // generation in `discover_taste_generations` and counts activations in
    // `revision`. Each write stores a whole new generation first and then
    // moves the pointer in one conditional statement, fenced on the
    // generation it replaces (`store::discover`, *Taste generations*).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_tastes (
        subject_key TEXT PRIMARY KEY NOT NULL,
        generation TEXT NOT NULL,
        revision INTEGER NOT NULL
    )",
    ),
    // One immutable write of a subject's taste. `taste_json` is the compact
    // ranking context; the taste profile (the axes, their works and their
    // calibration) is stored whole beside it: in `profile_json` when it fits
    // one piece, otherwise in `profile_parts` pieces in
    // `discover_taste_parts`. `input_digest` names the inputs the builder
    // read, `input_fence` the input revisions (`discover_input_revisions`)
    // it was activated at, and `base_generation` the generation it was staged to replace
    // (empty for a subject with none). `started_ms` is when the write began
    // and `retired_ms` when a newer generation replaced it (both Unix
    // milliseconds); a retired generation stays readable for a grace
    // period, and one that never became active is abandoned after an age,
    // never sooner.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_taste_generations (
        subject_key TEXT NOT NULL,
        generation TEXT NOT NULL,
        taste_json TEXT NOT NULL,
        seed_scope TEXT NOT NULL,
        computed_at TEXT NOT NULL,
        input_digest TEXT NOT NULL,
        input_fence TEXT NOT NULL DEFAULT '',
        base_generation TEXT NOT NULL,
        profile_json TEXT NOT NULL DEFAULT '',
        profile_parts INTEGER,
        started_ms INTEGER NOT NULL,
        retired_ms INTEGER,
        PRIMARY KEY (subject_key, generation)
    )",
    ),
    // Revisions of what a taste is built from (`store::taste_inputs`): one
    // counter per key, moved forward by one in the same atomic batch as a
    // write the key covers. A subject's key (`operator`, `user:<id>`,
    // `portal:<id>`) counts that person's taste choices; `*scope` counts
    // changes to what patrons may see, `*evidence` ratings, finishes, tags,
    // wishes, listening and account links, and `*catalog` work vectors and
    // metadata fills. A
    // taste generation is activated only while the counters it was verified
    // at still stand, and a reader compares them to tell a taste built
    // before a change. Counters only move forward and are never reset.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_input_revisions (
        fence_key TEXT PRIMARY KEY NOT NULL,
        revision INTEGER NOT NULL
    )",
    ),
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO discover_input_revisions (fence_key, revision) VALUES
        ('*scope', 0), ('*evidence', 0), ('*catalog', 0)",
    ),
    // A taste profile too wide for one statement or cell of the database
    // plugin, cut into pieces joined again in `seq` order under the
    // generation they belong to. A generation becomes active only once all
    // its pieces are in, so a profile is read whole or not at all.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_taste_parts (
        subject_key TEXT NOT NULL,
        generation TEXT NOT NULL,
        seq INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (subject_key, generation, seq)
    )",
    ),
    // A patron's own corrections to their taste profile, kept apart from
    // the derived taste so a rebuild never loses them (`store::taste_choices`).
    // One row per axis they renamed or weighted, by the axis's stable id; a
    // choice for an axis that is gone waits in case it comes back.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_taste_axis_choices (
        subject_key TEXT NOT NULL,
        axis_id TEXT NOT NULL,
        name TEXT,
        importance TEXT NOT NULL DEFAULT 'usual',
        updated_at TEXT NOT NULL,
        PRIMARY KEY (subject_key, axis_id)
    )",
    ),
    // Works a patron asked to leave out when their taste is worked out.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_taste_exclusions (
        subject_key TEXT NOT NULL,
        work_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (subject_key, work_id)
    )",
    ),
    // A patron's taste settings: whether the library's shelves may stand in
    // while they have few books of their own (`library_prior`, `on` or
    // `off`), and when a choice that changes how the taste is built (an
    // exclusion or this setting) last changed, so a reader can tell a
    // profile built before it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_taste_settings (
        subject_key TEXT PRIMARY KEY NOT NULL,
        library_prior TEXT NOT NULL DEFAULT 'on',
        changed_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_fetches (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        subject_key TEXT NOT NULL UNIQUE,
        fetched_at TEXT NOT NULL
    )",
    ),
    // Stored taste ranking of the shared request queue: one row per queue
    // entry (a wished-for work in one kind of recording, keyed as
    // `queue_entry_key` builds it), refreshed by the `discover_request_queue`
    // job (which deletes rows for entries no longer wished for, so no foreign
    // key is needed). Entry metadata and wish counts stay on `title_requests`
    // and are joined at read time.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_request_queue (
        entry_key TEXT PRIMARY KEY NOT NULL,
        owned INTEGER NOT NULL DEFAULT 0,
        taste_score REAL NOT NULL DEFAULT 0,
        reasons_json TEXT NOT NULL DEFAULT '[]',
        ranked_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS encrypted_secrets (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL,
        provider TEXT,
        account_type TEXT NOT NULL DEFAULT 'integration',
        account_id TEXT,
        name TEXT NOT NULL,
        format TEXT NOT NULL DEFAULT 'json',
        ciphertext BLOB NOT NULL,
        kdf_algorithm TEXT,
        kdf_salt BLOB,
        kdf_m_cost INTEGER,
        kdf_t_cost INTEGER,
        kdf_p_cost INTEGER,
        cipher_algorithm TEXT,
        cipher_nonce BLOB,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(kind, provider, account_type, account_id, name)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_encrypted_secrets_kind ON encrypted_secrets(kind)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_encrypted_secrets_account ON encrypted_secrets(account_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_encrypted_secrets_account_type ON encrypted_secrets(account_type)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS user_invites (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        token_hash TEXT NOT NULL UNIQUE,
        role TEXT NOT NULL,
        login_name TEXT,
        display_name TEXT,
        expires_at TEXT NOT NULL,
        redeemed_at TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r#"CREATE TABLE IF NOT EXISTS oidc_clients (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        client_id TEXT NOT NULL UNIQUE,
        client_secret_hash TEXT,
        redirect_uris_json TEXT NOT NULL,
        name TEXT,
        created_at TEXT NOT NULL,
        issue_refresh_token INTEGER NOT NULL DEFAULT 1,
        allowed_scopes_json TEXT NOT NULL DEFAULT '["openid","profile","email"]',
        enabled INTEGER NOT NULL DEFAULT 1,
        plugin_id TEXT,
        origin_config_key TEXT
    )"#,
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS oidc_auth_codes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        code_hash TEXT NOT NULL UNIQUE,
        client_id TEXT NOT NULL,
        user_id INTEGER NOT NULL,
        redirect_uri TEXT NOT NULL,
        code_challenge TEXT NOT NULL,
        code_challenge_method TEXT NOT NULL,
        scope TEXT NOT NULL,
        session_id INTEGER,
        expires_at TEXT NOT NULL,
        consumed_at TEXT,
        created_at TEXT NOT NULL
    )",
    ),
    // One row per grant: `grant_hash` stays and `token_hash` is the one
    // token valid now, so a used token is recognized by its grant.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS oidc_refresh_tokens (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        grant_hash TEXT NOT NULL UNIQUE,
        token_hash TEXT NOT NULL,
        client_id TEXT NOT NULL,
        user_id INTEGER NOT NULL,
        session_id INTEGER,
        scope TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        revoked_at TEXT,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS oidc_rp_states (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        state_hash TEXT NOT NULL UNIQUE,
        provider_id TEXT NOT NULL,
        pkce_verifier TEXT NOT NULL,
        nonce TEXT NOT NULL,
        purpose TEXT NOT NULL,
        user_id INTEGER,
        expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS webauthn_credentials (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL,
        credential_id TEXT NOT NULL UNIQUE,
        passkey_json TEXT NOT NULL,
        name TEXT,
        created_at TEXT NOT NULL,
        last_used_at TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_webauthn_credentials_user ON webauthn_credentials(user_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS webauthn_challenges (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        challenge_id TEXT NOT NULL UNIQUE,
        user_id INTEGER,
        kind TEXT NOT NULL,
        state_json TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_oidc_rp_states_expires ON oidc_rp_states(expires_at)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_webauthn_challenges_expires ON webauthn_challenges(expires_at)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS bookclerk_receipts (
        operation_id TEXT PRIMARY KEY NOT NULL,
        operation_kind TEXT NOT NULL,
        request_hash TEXT NOT NULL,
        status TEXT NOT NULL,
        payload TEXT,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        consume_key TEXT UNIQUE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_bookclerk_receipts_expires ON bookclerk_receipts(expires_at)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS jobs (
        id TEXT PRIMARY KEY NOT NULL,
        kind TEXT NOT NULL,
        state TEXT NOT NULL,
        priority INTEGER NOT NULL DEFAULT 0,
        resource_class TEXT NOT NULL,
        payload TEXT NOT NULL,
        progress TEXT,
        attempt_count INTEGER NOT NULL DEFAULT 0,
        max_attempts INTEGER NOT NULL DEFAULT 3,
        run_after TEXT NOT NULL,
        lease_owner TEXT,
        lease_expires_at TEXT,
        dedup_key TEXT NOT NULL,
        error_kind TEXT,
        error_message TEXT,
        cancel_requested INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        started_at TEXT,
        finished_at TEXT,
        lease_generation INTEGER NOT NULL DEFAULT 0,
        trace_parent TEXT NOT NULL DEFAULT ''
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_jobs_claim ON jobs(resource_class, state, run_after, priority)",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_jobs_dedup ON jobs(dedup_key, state)"),
    MigrationOp::Schema(
        r"CREATE UNIQUE INDEX IF NOT EXISTS idx_jobs_dedup_active
        ON jobs(dedup_key) WHERE state IN ('pending', 'running')",
    ),
    MigrationOp::Schema(
        // `job_id` is a job, or the upload of a branch's offered copy, so it
        // references neither table; the scratch sweep drops the rows of
        // owners that are gone.
        r"CREATE TABLE IF NOT EXISTS job_temp_paths (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        job_id TEXT NOT NULL,
        path TEXT NOT NULL,
        created_at TEXT NOT NULL,
        reserved_bytes INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_job_temp_paths_job ON job_temp_paths(job_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS job_secret_handoffs (
        job_id TEXT NOT NULL,
        lease_generation INTEGER NOT NULL,
        kind TEXT NOT NULL,
        provider TEXT NOT NULL,
        account_id TEXT NOT NULL,
        name TEXT NOT NULL,
        node_id TEXT NOT NULL,
        handed_at TEXT NOT NULL,
        PRIMARY KEY (job_id, lease_generation, kind, provider, account_id, name),
        FOREIGN KEY(job_id) REFERENCES jobs(id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE UNIQUE INDEX IF NOT EXISTS idx_job_temp_paths_job_path
        ON job_temp_paths(job_id, path)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS domain_events (
        id TEXT PRIMARY KEY NOT NULL,
        event_type TEXT NOT NULL,
        schema_version INTEGER NOT NULL,
        occurred_at TEXT NOT NULL,
        account_id TEXT NOT NULL DEFAULT '',
        source TEXT NOT NULL DEFAULT '',
        correlation_id TEXT NOT NULL DEFAULT '',
        causation_id TEXT NOT NULL DEFAULT '',
        dedup_key TEXT NOT NULL,
        payload TEXT NOT NULL,
        ordering_key TEXT NOT NULL DEFAULT '',
        dispatch_state TEXT NOT NULL,
        created_at TEXT NOT NULL,
        wake_pending INTEGER NOT NULL DEFAULT 1,
        wake_lease_owner TEXT,
        wake_lease_expires_at TEXT,
        wake_cursor_at TEXT NOT NULL DEFAULT '',
        wake_cursor_id TEXT NOT NULL DEFAULT '',
        dispatch_snapshot_json TEXT NOT NULL DEFAULT '',
        queue_name TEXT NOT NULL DEFAULT 'core.events',
        content_type TEXT NOT NULL DEFAULT 'json',
        deliver_after TEXT NOT NULL DEFAULT '',
        trace_parent TEXT NOT NULL DEFAULT '',
        UNIQUE(queue_name, account_id, source, event_type, dedup_key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_domain_events_queue ON domain_events(queue_name, created_at, id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_domain_events_dispatch_created ON domain_events(dispatch_state, created_at, id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_domain_events_wake_pending ON domain_events(created_at, id) WHERE wake_pending = 1",
    ),
    // Prefix reads of one event type's dedup keys across accounts and
    // sources: whether an edition's acquire state changed through any of
    // its holdings since its last `book_acquired`.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_domain_events_type_key ON domain_events(queue_name, event_type, dedup_key)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS event_deliveries (
        id TEXT PRIMARY KEY NOT NULL,
        event_id TEXT NOT NULL,
        plugin_id TEXT NOT NULL,
        idempotency_key TEXT NOT NULL UNIQUE,
        state TEXT NOT NULL,
        attempt_count INTEGER NOT NULL DEFAULT 0,
        max_attempts INTEGER NOT NULL DEFAULT 8,
        lease_owner TEXT,
        lease_expires_at TEXT,
        lease_generation INTEGER NOT NULL DEFAULT 0,
        run_after TEXT NOT NULL,
        invocation_sequence INTEGER NOT NULL DEFAULT 0,
        resume_pending INTEGER NOT NULL DEFAULT 0,
        checkpoint_json TEXT,
        checkpoint_schema_version INTEGER NOT NULL DEFAULT 0,
        ordering_key TEXT NOT NULL DEFAULT '',
        outcome TEXT,
        error_message TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        cancel_requested INTEGER NOT NULL DEFAULT 0,
        resource_class TEXT NOT NULL DEFAULT 'network',
        wake_event_type TEXT NOT NULL DEFAULT '',
        wake_filter_json TEXT NOT NULL DEFAULT '',
        wake_grants_json TEXT NOT NULL DEFAULT '',
        queue_name TEXT NOT NULL DEFAULT 'core.events',
        trace_parent TEXT NOT NULL DEFAULT '',
        UNIQUE(event_id, plugin_id),
        FOREIGN KEY(event_id) REFERENCES domain_events(id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_deliveries_queue_state ON event_deliveries(queue_name, state)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_deliveries_claim ON event_deliveries(state, run_after, created_at)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_deliveries_plugin_order ON event_deliveries(plugin_id, ordering_key, created_at)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_deliveries_wake ON event_deliveries(state, wake_event_type)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_deliveries_plugin_running ON event_deliveries(plugin_id, state)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS event_subscriber_nodes (
        node_id TEXT NOT NULL,
        plugin_id TEXT NOT NULL,
        subscriptions_json TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1,
        heartbeat_at TEXT NOT NULL,
        PRIMARY KEY (node_id, plugin_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_subscriber_nodes_heartbeat
        ON event_subscriber_nodes(heartbeat_at)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS event_outbox_stats (
        id INTEGER PRIMARY KEY NOT NULL,
        retries_total INTEGER NOT NULL DEFAULT 0,
        suspensions_total INTEGER NOT NULL DEFAULT 0,
        dead_letters_total INTEGER NOT NULL DEFAULT 0,
        dispatch_latency_ms_sum INTEGER NOT NULL DEFAULT 0,
        dispatch_count INTEGER NOT NULL DEFAULT 0,
        handler_latency_ms_sum INTEGER NOT NULL DEFAULT 0,
        handler_count INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO event_outbox_stats (
        id, retries_total, suspensions_total, dead_letters_total,
        dispatch_latency_ms_sum, dispatch_count, handler_latency_ms_sum, handler_count
    ) VALUES (1, 0, 0, 0, 0, 0, 0, 0)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS bookclerk_slots (
        slot_key TEXT PRIMARY KEY NOT NULL,
        bump INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_databases (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        plugin_id TEXT NOT NULL,
        binding TEXT NOT NULL,
        adapter_plugin_key TEXT NOT NULL,
        backend_kind TEXT NOT NULL,
        unit_ref TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE(plugin_id, binding)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_databases_plugin ON plugin_databases(plugin_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS library_identity (
        id INTEGER PRIMARY KEY NOT NULL,
        library_id TEXT NOT NULL,
        secret_fingerprint TEXT NOT NULL,
        schema_state TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS nodes (
        node_id TEXT PRIMARY KEY NOT NULL,
        library_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        incarnation TEXT NOT NULL,
        heartbeat_at TEXT NOT NULL,
        software_version TEXT NOT NULL,
        schema_state TEXT NOT NULL,
        compatible INTEGER NOT NULL,
        logical_cpus INTEGER,
        cpu_max_quota_us INTEGER,
        cpu_max_period_us INTEGER,
        memory_max_bytes INTEGER,
        memory_current_bytes INTEGER,
        memory_anon_bytes INTEGER,
        files_dir_free_bytes INTEGER,
        scratch_bytes INTEGER,
        target TEXT NOT NULL DEFAULT '',
        labels_json TEXT NOT NULL DEFAULT '[]',
        kind TEXT NOT NULL DEFAULT 'shared' CHECK (kind IN ('shared', 'branch')),
        owner_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
        share_books INTEGER CHECK (share_books IN (0, 1)),
        include_branches INTEGER CHECK (include_branches IN (0, 1)),
        catalog_fence INTEGER NOT NULL DEFAULT 0,
        catalog_cursor TEXT NOT NULL DEFAULT '',
        catalog_pass_started_at TEXT,
        catalog_synced_at TEXT,
        catalog_full_pass_at TEXT,
        acquire_members_books INTEGER NOT NULL DEFAULT 0 CHECK (acquire_members_books IN (0, 1)),
        owner_confirmed INTEGER NOT NULL DEFAULT 0 CHECK (owner_confirmed IN (0, 1))
    )",
    ),
    // Who holds a store listing (docs/adr/library-data-model.md): a store
    // account of the listing's plugin, a branch library node, or a patron
    // who uploaded the book (entitlement `own`, over a `core.import`
    // listing; docs/adr/uploads-and-ingest.md). The typed columns carry the
    // foreign keys, so deleting the account, node or person drops its
    // holdings; `holder` is the stored key (`account:<id>` / `node:<id>` /
    // `patron:<user id>`, `bookclerk_resolve::Holder`) the uniqueness and the
    // resolver read. `access` says whether the holder can download or play
    // the title now (`bookclerk_resolve::HoldingAccess`): a store can keep a
    // title in the holder's library after its terms end (a membership title
    // that left the catalog), and acquire leaves an `ended` holding alone. `id` is new for each holding, so a title removed and
    // held again announces itself again (`holding_added:<id>`). `seen_pass`
    // is the scan pass that last listed it (`account_scan_state.pass_id`);
    // a complete full pass removes the account's holdings it did not list.
    // A node holding is a title that branch shares with this library
    // (`control_plane::branch_catalog`): `share_ref` is `store:product_id` as
    // the branch named it, `share_title` the title as received (JSON
    // `CatalogTitle`), `share_digest` its manifest digest and
    // `delivered_digest` the digest whose files reached this library,
    // `refused_digest` / `refused_at` an upload of that digest refused for
    // good (asked for again a day later or once the manifest changes); its
    // `seen_pass` is the branch's catalog pass. Account holdings leave them
    // empty. `vouched` is 1 when the scan that last listed an account holding
    // is one the library trusts for everyone (its own, or one by an Owner's
    // or Administrator's branch): only those open a book a patron's reading limit hides
    // (docs/adr/patron-scopes.md).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS holdings (
        id TEXT PRIMARY KEY NOT NULL,
        listing_id TEXT NOT NULL REFERENCES store_listings(id) ON DELETE CASCADE,
        holder TEXT NOT NULL,
        holder_kind TEXT NOT NULL CHECK (holder_kind IN ('account', 'node', 'patron')),
        plugin_key TEXT,
        account_id TEXT,
        node_id TEXT REFERENCES nodes(node_id) ON DELETE CASCADE,
        user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
        entitlement TEXT NOT NULL CHECK (entitlement IN ('purchase', 'plus', 'loan', 'free', 'own')),
        access TEXT NOT NULL DEFAULT 'available' CHECK (access IN ('available', 'ended')),
        purchased_at TEXT,
        seen_pass TEXT,
        vouched INTEGER NOT NULL DEFAULT 0 CHECK (vouched IN (0, 1)),
        share_ref TEXT,
        share_title TEXT,
        share_digest TEXT,
        delivered_digest TEXT,
        delivered_at TEXT,
        refused_digest TEXT,
        refused_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (listing_id, holder),
        FOREIGN KEY (plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE,
        CHECK ((holder_kind = 'account' AND plugin_key IS NOT NULL AND account_id IS NOT NULL
                AND node_id IS NULL AND user_id IS NULL)
            OR (holder_kind = 'node' AND node_id IS NOT NULL AND plugin_key IS NULL
                AND account_id IS NULL AND user_id IS NULL)
            OR (holder_kind = 'patron' AND user_id IS NOT NULL AND plugin_key IS NULL
                AND account_id IS NULL AND node_id IS NULL)),
        CHECK (holder_kind = 'node' OR (share_ref IS NULL AND share_title IS NULL
            AND share_digest IS NULL AND delivered_digest IS NULL AND delivered_at IS NULL
            AND refused_digest IS NULL AND refused_at IS NULL))
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_holdings_account ON holdings(plugin_key, account_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_holdings_node ON holdings(node_id, share_ref)",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_holdings_holder ON holdings(holder)"),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_holdings_user ON holdings(user_id)"),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_nodes_heartbeat ON nodes(heartbeat_at)"),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_nodes_owner ON nodes(owner_user_id)"),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS configuration_documents (
        scope_type TEXT NOT NULL,
        scope_id TEXT NOT NULL,
        namespace TEXT NOT NULL,
        schema_version INTEGER NOT NULL,
        revision INTEGER NOT NULL,
        document_json TEXT NOT NULL,
        document_parts INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL,
        updated_by TEXT NOT NULL,
        write_operation_id TEXT NOT NULL,
        PRIMARY KEY (scope_type, scope_id, namespace)
    )",
    ),
    // A configuration document too wide for one cell or statement of the
    // database plugin, cut into pieces joined again in `seq` order. The
    // pieces go in under the write's operation id, in the batch that
    // replaces the document or before it; the document row then names that
    // operation and its piece count (its `document_json` empty), and the
    // same batch drops every piece the row does not name.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS configuration_document_parts (
        scope_type TEXT NOT NULL,
        scope_id TEXT NOT NULL,
        namespace TEXT NOT NULL,
        parts_id TEXT NOT NULL,
        seq INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (scope_type, scope_id, namespace, parts_id, seq)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS configuration_audit (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        scope_type TEXT NOT NULL,
        scope_id TEXT NOT NULL,
        namespace TEXT NOT NULL,
        schema_version INTEGER NOT NULL,
        revision INTEGER NOT NULL,
        actor TEXT NOT NULL,
        recorded_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_configuration_audit_doc
        ON configuration_audit(scope_type, scope_id, namespace, revision)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS configuration_changes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        scope_type TEXT NOT NULL,
        scope_id TEXT NOT NULL,
        namespace TEXT NOT NULL,
        revision INTEGER NOT NULL,
        committed_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_configuration_changes_doc
        ON configuration_changes(scope_type, scope_id, namespace, id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS storage_scan_rows (
        scan_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        identity TEXT NOT NULL,
        object_key TEXT NOT NULL,
        size INTEGER NOT NULL DEFAULT 0,
        media_rank INTEGER NOT NULL DEFAULT 0,
        is_audio INTEGER NOT NULL DEFAULT 0,
        claimed INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (scan_id, kind, identity, object_key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_storage_scan_identity ON storage_scan_rows(scan_id, kind, identity)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS storage_scan_generations (
        scan_id TEXT PRIMARY KEY NOT NULL,
        instance_id TEXT NOT NULL,
        job_id TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL,
        completed INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_instances (
        plugin_instance_id TEXT PRIMARY KEY NOT NULL,
        plugin_key TEXT NOT NULL,
        display_name TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL,
        created_by TEXT NOT NULL,
        owner_node_id TEXT
    )",
    ),
    // Settings schema a host pinned from the installed manifest. Writes from
    // any API host validate against this row; a host with a newer package
    // version (or a different schema at the same version) replaces it by
    // compare-and-swap, and an older package refuses to spawn against it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_schemas (
        plugin_key TEXT PRIMARY KEY NOT NULL,
        manifest_id TEXT NOT NULL,
        schema_sha256 TEXT NOT NULL,
        package_version TEXT NOT NULL,
        schema_version INTEGER NOT NULL,
        settings_json TEXT NOT NULL,
        families_json TEXT NOT NULL DEFAULT '[]',
        account_permissions_json TEXT NOT NULL DEFAULT '[]',
        recorded_at TEXT NOT NULL,
        recorded_by_node TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_instances_plugin_key
        ON plugin_instances(plugin_key)",
    ),
    // Default enrollment for one plugin key. Explicit create_plugin_instance
    // does not write this row, so two instances may still share a key.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_instance_defaults (
        plugin_key TEXT PRIMARY KEY NOT NULL,
        plugin_instance_id TEXT NOT NULL,
        FOREIGN KEY (plugin_instance_id) REFERENCES plugin_instances(plugin_instance_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_deployments (
        deployment_id TEXT PRIMARY KEY NOT NULL,
        plugin_instance_id TEXT NOT NULL,
        node_id TEXT NOT NULL,
        desired TEXT NOT NULL CHECK (desired IN ('present', 'absent', 'placed', 'unplaced')),
        revision INTEGER NOT NULL,
        updated_at TEXT NOT NULL,
        updated_by TEXT NOT NULL,
        UNIQUE (plugin_instance_id, node_id),
        FOREIGN KEY (plugin_instance_id) REFERENCES plugin_instances(plugin_instance_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_deployments_host_id
        ON plugin_deployments(node_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_deployment_observations (
        deployment_id TEXT NOT NULL,
        node_id TEXT NOT NULL,
        incarnation TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('materialized', 'running', 'healthy', 'error', 'retired')),
        detail TEXT NOT NULL,
        applied_config_revision INTEGER,
        observed_at TEXT NOT NULL,
        reserved_memory_bytes INTEGER,
        reserved_cpu_millicores INTEGER,
        PRIMARY KEY (deployment_id, node_id),
        FOREIGN KEY (deployment_id) REFERENCES plugin_deployments(deployment_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_deployment_observations_host_id
        ON plugin_deployment_observations(node_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_kv (
        plugin_key TEXT NOT NULL,
        namespace TEXT NOT NULL,
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        metadata TEXT NOT NULL DEFAULT '',
        expires_at TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, namespace, key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_kv_expires
        ON plugin_kv(expires_at)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_versions (
        plugin_key TEXT NOT NULL,
        version TEXT NOT NULL,
        manifest_id TEXT NOT NULL,
        manifest_toml TEXT NOT NULL,
        settings_json TEXT NOT NULL,
        artifacts_json TEXT NOT NULL,
        publisher_verified INTEGER NOT NULL,
        grant_json TEXT NOT NULL DEFAULT '',
        coordinate TEXT NOT NULL DEFAULT '',
        installed_at TEXT NOT NULL,
        installed_by TEXT NOT NULL,
        PRIMARY KEY (plugin_key, version)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_installs (
        plugin_key TEXT PRIMARY KEY NOT NULL,
        version TEXT NOT NULL,
        revision INTEGER NOT NULL,
        updated_at TEXT NOT NULL,
        updated_by TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_placements (
        plugin_instance_id TEXT PRIMARY KEY NOT NULL,
        replicas INTEGER CHECK (replicas IS NULL OR replicas >= 0),
        constraints_json TEXT NOT NULL DEFAULT '[]',
        revision INTEGER NOT NULL,
        updated_at TEXT NOT NULL,
        updated_by TEXT NOT NULL,
        placed INTEGER NOT NULL DEFAULT 0,
        detail TEXT NOT NULL DEFAULT '',
        scheduled_at TEXT NOT NULL DEFAULT '',
        FOREIGN KEY (plugin_instance_id) REFERENCES plugin_instances(plugin_instance_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS node_status (
        node_id TEXT PRIMARY KEY NOT NULL,
        incarnation TEXT NOT NULL,
        started_at TEXT NOT NULL,
        heartbeat_at TEXT NOT NULL,
        heartbeat_ms INTEGER NOT NULL,
        interval_ms INTEGER NOT NULL,
        cpu_millicores INTEGER NOT NULL,
        memory_bytes INTEGER,
        cpu_budget_millicores INTEGER NOT NULL,
        memory_budget_bytes INTEGER,
        schedulable INTEGER NOT NULL,
        cpu_used_millicores INTEGER,
        memory_available_bytes INTEGER,
        files_dir_free_bytes INTEGER,
        reserved_cpu_millicores INTEGER NOT NULL,
        reserved_memory_bytes INTEGER NOT NULL,
        running_guests INTEGER NOT NULL,
        availability_ppm INTEGER NOT NULL,
        online_since_ms INTEGER NOT NULL,
        cache_bytes INTEGER,
        cache_budget_bytes INTEGER,
        cache_swept_ms INTEGER,
        public_origin TEXT
    )",
    ),
    MigrationOp::Schema(super::LIBRARY_LEASES_DDL),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_artifacts (
        sha256 TEXT PRIMARY KEY NOT NULL,
        size INTEGER NOT NULL,
        chunk_bytes INTEGER NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_artifact_chunks (
        sha256 TEXT NOT NULL,
        chunk_bytes INTEGER NOT NULL,
        seq INTEGER NOT NULL,
        data BLOB NOT NULL,
        PRIMARY KEY (sha256, chunk_bytes, seq)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS node_enrollment_links (
        link_id TEXT PRIMARY KEY NOT NULL,
        invite_key TEXT NOT NULL UNIQUE,
        for_user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        label TEXT NOT NULL DEFAULT '',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        redeemed_at TEXT,
        redeemed_node_id TEXT,
        revoked_at TEXT,
        bring_accounts INTEGER NOT NULL DEFAULT 0,
        owner_confirmed INTEGER NOT NULL DEFAULT 0 CHECK (owner_confirmed IN (0, 1))
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_node_enrollment_links_user ON node_enrollment_links(for_user_id)",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS node_credentials (
        node_id TEXT PRIMARY KEY NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE,
        sign_public_key BLOB NOT NULL,
        box_public_key BLOB NOT NULL,
        link_id TEXT NOT NULL UNIQUE,
        enrolled_at TEXT NOT NULL,
        revoked_at TEXT,
        last_connected_at TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS library_links (
        parent_library_id TEXT PRIMARY KEY NOT NULL,
        owner_origin TEXT NOT NULL,
        remote_node_id TEXT NOT NULL,
        spki_pin TEXT,
        library_key TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('active', 'revoked', 'left')),
        enrolled_at TEXT NOT NULL,
        share_books INTEGER NOT NULL DEFAULT 1 CHECK (share_books IN (0, 1)),
        include_branches INTEGER NOT NULL DEFAULT 1 CHECK (include_branches IN (0, 1)),
        ancestry_json TEXT NOT NULL DEFAULT '[]',
        work_for_members INTEGER NOT NULL DEFAULT 0 CHECK (work_for_members IN (0, 1)),
        keep_member_copies INTEGER NOT NULL DEFAULT 0 CHECK (keep_member_copies IN (0, 1)),
        max_jobs INTEGER CHECK (max_jobs IS NULL OR (max_jobs >= 0 AND max_jobs <= 16)),
        list_members_books INTEGER NOT NULL DEFAULT 1 CHECK (list_members_books IN (0, 1)),
        keep_copies INTEGER NOT NULL DEFAULT 1 CHECK (keep_copies IN (0, 1)),
        person_user_id INTEGER
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS remote_plugin_consents (
        parent_library_id TEXT NOT NULL,
        plugin_key TEXT NOT NULL,
        requested_version TEXT NOT NULL,
        requested_grant_json TEXT NOT NULL,
        requested_artifact_url TEXT NOT NULL,
        requested_artifact_sha256 TEXT NOT NULL,
        requested_artifact_payload_sha256 TEXT NOT NULL,
        version TEXT,
        approved_request_json TEXT,
        approved_artifact_url TEXT,
        approved_artifact_sha256 TEXT,
        approved_artifact_payload_sha256 TEXT,
        grant_json TEXT,
        approved_at TEXT,
        approved_by TEXT,
        revoked_at TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (parent_library_id, plugin_key)
    )",
    ),
    // H-4 step 9: one title's streamed upload from a branch node. Only the
    // token's hash is stored; nothing of the files is.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS node_upload_sessions (
        upload_id TEXT PRIMARY KEY NOT NULL,
        token_hash TEXT NOT NULL UNIQUE,
        node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE,
        job_id TEXT NOT NULL,
        lease_generation INTEGER NOT NULL,
        receiving_node_id TEXT NOT NULL,
        holding_id TEXT NOT NULL,
        primary_key TEXT NOT NULL,
        manifest_json TEXT NOT NULL,
        received_json TEXT NOT NULL DEFAULT '[]',
        state TEXT NOT NULL CHECK (state IN ('open', 'committed', 'aborted', 'discarding')),
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        committed_at TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_node_upload_sessions_job ON node_upload_sessions(job_id)",
    ),
    // One ingest batch (docs/adr/uploads-and-ingest.md): files a patron
    // uploaded, staged on `node_id` under `uploads/<id>/`, or references
    // into a storage instance acting as an intake (`intake_instance`).
    // Every book the batch stores is held by `user_id`. `state` runs
    // open -> committed -> running -> done | failed, or cancelled from
    // open or committed; `updated_at` is the last activity, which the
    // idle prune reads. `declared_bytes` is the sum of the members' sizes,
    // which the per-person staging quota counts while the batch is live.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS ingest_batches (
        id TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        node_id TEXT NOT NULL,
        source TEXT NOT NULL CHECK (source IN ('upload', 'intake')),
        intake_instance TEXT,
        state TEXT NOT NULL
            CHECK (state IN ('open', 'committed', 'running', 'done', 'failed', 'cancelled')),
        file_count INTEGER NOT NULL,
        declared_bytes INTEGER NOT NULL,
        job_id TEXT,
        detail TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        finished_at TEXT,
        CHECK ((source = 'upload' AND intake_instance IS NULL)
            OR (source = 'intake' AND intake_instance IS NOT NULL))
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_ingest_batches_user ON ingest_batches(user_id, state)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_ingest_batches_state ON ingest_batches(state, updated_at)",
    ),
    // One file of an ingest batch, numbered from 0 in manifest order;
    // files an archive member expanded into follow, with `parent_no` the
    // archive's number. `path` is the file's relative path in the batch
    // (`bookclerk_archive::EntryPath`), or for a refused archive entry the
    // sanitized name it had. A staged member's bytes are at
    // `uploads/<batch>/files/<member_no>` and `received` counts them; an
    // intake member names `storage_key` and its `signature` instead.
    // `outcome` is what the job decided, with `reason` for a refusal or
    // failure and `edition_id` for a stored book's edition.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS ingest_members (
        batch_id TEXT NOT NULL REFERENCES ingest_batches(id) ON DELETE CASCADE,
        member_no INTEGER NOT NULL,
        parent_no INTEGER,
        path TEXT NOT NULL,
        size INTEGER NOT NULL,
        sha256 TEXT,
        received INTEGER NOT NULL DEFAULT 0,
        storage_key TEXT,
        signature TEXT,
        outcome TEXT NOT NULL DEFAULT 'pending'
            CHECK (outcome IN ('pending', 'expanded', 'matched', 'needs_review', 'duplicate', 'refused', 'failed')),
        reason TEXT,
        edition_id TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (batch_id, member_no)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_ingest_members_outcome ON ingest_members(outcome, batch_id)",
    ),
    // A reader's leave to download the copy this library holds of one
    // edition (`copy.grant`). Only the token's hash is stored. The holder
    // is the asking branch node or a clerk's library card; every download
    // re-checks it, the person and the edition, so a row only bounds the
    // token's life and pins the files it was granted for.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS copy_grants (
        copy_id TEXT PRIMARY KEY NOT NULL,
        token_hash TEXT NOT NULL UNIQUE,
        holder_kind TEXT NOT NULL CHECK (holder_kind IN ('node', 'card')),
        holder_id TEXT NOT NULL,
        user_id INTEGER NOT NULL,
        edition_id TEXT NOT NULL,
        serving_node_id TEXT NOT NULL,
        destination TEXT NOT NULL,
        files_digest TEXT NOT NULL,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_copy_grants_expires ON copy_grants(expires_at)",
    ),
    // Every file key an acquire or a host upload wrote, per output
    // destination, and the edition it belongs to (`owner_kind = 'edition'`),
    // so an upload is never granted another edition's file in a folder
    // titles share. A title a branch shares here is a node holding, so its
    // keys are its edition's too. `writer` is the host upload id that
    // claimed the key last (a branch's catalog upload included), or
    // `acquire:<32 hex>` for the acquire run on the node itself that wrote
    // it (`acquire` for a branch's import of its owner's title). `role` says what the file is. The probe
    // result (`content_type`, `bitrate_kbps`, `lossless`, set at
    // `probed_at`) and the storefront the copy came from (`source_store`)
    // decide whether a later copy of the same edition replaces it, and tell
    // a branch what the library's copy is before it asks for it.
    // `copy_format` and `copy_quality` name the library copy
    // (`output.copies`) an acquire wrote an audio file for (`m4b` /
    // `original`, `mp3` / `64k-mono`); both are null for files that belong
    // to no one copy (sidecars, the PDF) and for uploads. `copy_language`
    // is the language (normalized, `en`; `und` for a stream that names
    // none) a copy made once per language wrote the file in, when the
    // delivery had a stream per language; null for every other file. It
    // tells that copy's languages apart (`other_language_files`) without
    // reading names. `play_order` is where an audio file plays among the
    // files its writer wrote on the destination, from 1; null when unknown,
    // and readers then order the copy by name.
    // `supplied_by_node` is the branch that sent the copy whose primary
    // audio the row is (or the stored copy it was made from), and
    // `supplied_by_user` the user who owned the branch then; both null for
    // a copy downloaded here. Neither references its table, so what an
    // Owner looks up later outlives the branch and the account.
    // What the same probe found about each audio stream of
    // the file is in `edition_file_streams`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_files (
        destination TEXT NOT NULL,
        storage_key TEXT NOT NULL,
        owner_kind TEXT NOT NULL CHECK (owner_kind IN ('edition')),
        owner_id TEXT NOT NULL,
        role TEXT NOT NULL CHECK (role IN ('audio', 'part', 'chapter', 'pdf', 'cover', 'sidecar', 'transcript', 'epub')),
        lossless INTEGER NOT NULL DEFAULT 0,
        bitrate_kbps INTEGER,
        content_type TEXT,
        source_store TEXT,
        probed_at TEXT,
        sha256 TEXT,
        copy_format TEXT CHECK (copy_format IN ('m4b', 'mp3', 'mp3_chapters', 'original', 'opus')),
        copy_quality TEXT,
        copy_language TEXT CHECK (copy_language IS NULL OR copy_format IS NOT NULL),
        writer TEXT NOT NULL,
        written_at TEXT NOT NULL,
        write_complete INTEGER NOT NULL DEFAULT 1 CHECK (write_complete IN (0, 1)),
        lead_in_cut_ms INTEGER,
        tail_cut_ms INTEGER,
        play_order INTEGER,
        supplied_by_node TEXT,
        supplied_by_user INTEGER CHECK (supplied_by_user IS NULL OR supplied_by_node IS NOT NULL),
        PRIMARY KEY (destination, storage_key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_files_owner ON edition_files(owner_kind, owner_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_files_writer ON edition_files(writer)",
    ),
    // Each audio stream a probe found in one stored file
    // (docs/adr/audio-streams.md): a file can carry several (languages,
    // a commentary, a second quality), and every one is kept. `stream_index`
    // counts the file's audio streams from 0 in container order;
    // `track_ref` is the container's own id for it (the MP4 track id, the
    // Ogg serial). `probed_at` is the `edition_files.probed_at` of the probe
    // that wrote the row: a reader takes a file's streams only when the two
    // match, so a re-claim that clears the file's probe also retires its
    // streams, and the probe's batch replaces them in the same transaction.
    // `language` is the normalized primary language code (`en`), null when
    // the file does not say; `role` is what the stream is to a listener;
    // exactly one stream of a probe is the default (`is_default`), the one
    // a player without a track picker plays. `bitrate_kbps` is the stream's
    // own average when the container states it; `duration_ms` is the
    // running time a player sees (null when unknown, never 0), and a
    // quality upgrade compares `codec`, `aac_profile` and the bitrate with
    // what a store offers now. `expression_id` is the expression the
    // stream reads (docs/adr/audio-streams.md, decision 2): the edition's
    // own for a stream in its language or in none, the work's expression
    // in the stream's language otherwise (created when the work has none);
    // null for a commentary or a description, which read no expression,
    // and until the stream is linked.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_file_streams (
        destination TEXT NOT NULL,
        storage_key TEXT NOT NULL,
        stream_index INTEGER NOT NULL CHECK (stream_index >= 0 AND stream_index < 32),
        probed_at TEXT NOT NULL,
        track_ref INTEGER NOT NULL CHECK (track_ref >= 0),
        language TEXT,
        name TEXT,
        role TEXT NOT NULL CHECK (role IN ('main', 'dub', 'commentary', 'description', 'other')),
        is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
        alt_group INTEGER CHECK (alt_group > 0),
        codec TEXT,
        aac_profile TEXT CHECK (aac_profile IN ('lc', 'he', 'he_v2', 'xhe')),
        channels INTEGER CHECK (channels > 0),
        sample_rate_hz INTEGER CHECK (sample_rate_hz > 0),
        bitrate_kbps INTEGER CHECK (bitrate_kbps > 0),
        duration_ms INTEGER CHECK (duration_ms > 0),
        expression_id TEXT REFERENCES expressions(id) ON DELETE SET NULL,
        PRIMARY KEY (destination, storage_key, stream_index),
        FOREIGN KEY(destination, storage_key) REFERENCES edition_files(destination, storage_key) ON DELETE CASCADE
    )",
    ),
    // Each edition's acquire state (docs/adr/library-data-model.md): files
    // belong to editions, so one acquire serves every title of the edition.
    // `holding_id` is the account holding (`holdings.id`) whose title's
    // write set the row. Once acquired, only that holding's writes change
    // the row (or any holding's, after that one is gone), never a sibling
    // holding's queued, downloading or failed attempt. An edition with no
    // row is not acquired. The `pdf_*` columns hold the edition's companion
    // PDF the same way, with `pdf_holding_id` the holding whose write set
    // them. `announce_round` is the id of the last acquire event
    // but `book_acquired` published for the edition, set under the row's lock; a
    // `book_acquired` dedup key ends with it, so an acquire announces once
    // per round.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_acquisitions (
        edition_id TEXT PRIMARY KEY NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        status TEXT NOT NULL CHECK (status IN ('not_acquired', 'queued', 'downloading', 'acquired', 'error')),
        storage_key TEXT,
        error_message TEXT,
        holding_id TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        pdf_status TEXT NOT NULL DEFAULT 'not_acquired' CHECK (pdf_status IN ('not_acquired', 'queued', 'downloading', 'acquired', 'error')),
        pdf_storage_key TEXT,
        pdf_holding_id TEXT,
        announce_round TEXT NOT NULL DEFAULT ''
    )",
    ),
    // Each edition's copies at each destination (docs/adr/storage-destinations.md,
    // decision 3), one row per output copy (`copy_format` and `copy_quality`,
    // the same words as the file's `edition_files` row) and, for a copy made
    // once per language, per `copy_language`. Empty words name no output copy:
    // audio a branch uploaded. A row is `stored` once the destination holds
    // the complete files at `storage_key` (the copy's primary audio key
    // there), `pending` while a failed
    // or unavailable target waits for its next attempt at `next_attempt_at`,
    // and `failed` once `attempts` reached the retry limit. An acquire
    // succeeds on the first stored copy; the rest are retried in the
    // background. A destination with no row has no copy of the edition.
    // Playback and store sync read the cut of the copy they mean:
    // `lead_in_cut_ms` and `tail_cut_ms` say how much of the store's
    // timeline that copy leaves out (docs/adr/store-personal-state.md): what
    // the store fetch that made it cut from the start and the end (Audible's
    // brand intro and outro when trimming is on), zeros when it cut nothing,
    // NULL when unknown (a copy taken from another library). They are the
    // same columns of the primary audio's `edition_files` row, which the
    // acquire writes with the file, copied here when the copy is recorded.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_copies (
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        destination TEXT NOT NULL,
        copy_format TEXT NOT NULL DEFAULT '' CHECK (copy_format IN ('', 'm4b', 'mp3', 'mp3_chapters', 'original', 'opus')),
        copy_quality TEXT NOT NULL DEFAULT '',
        copy_language TEXT NOT NULL DEFAULT '',
        state TEXT NOT NULL CHECK (state IN ('stored', 'pending', 'failed', 'missing')),
        storage_key TEXT,
        attempts INTEGER NOT NULL DEFAULT 0,
        next_attempt_at TEXT,
        last_error TEXT,
        updated_at TEXT NOT NULL,
        write_id TEXT NOT NULL DEFAULT '',
        lead_in_cut_ms INTEGER,
        tail_cut_ms INTEGER,
        PRIMARY KEY (edition_id, destination, copy_format, copy_quality, copy_language)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_copies_due ON edition_copies(state, next_attempt_at)",
    ),
    // The last known state of every object at each destination
    // (docs/adr/storage-destinations.md, decision 5), kept by the
    // destination sync pass from the destination's change feed and its
    // scheduled listing. `changed_seq` is the destination's change sequence
    // when the row last changed, so readers page what changed since a
    // sequence; `listed_seq` the sequence of the last listing or feed page
    // that saw the object. A removed object stays as a tombstone
    // (`removed` = 1) for 30 days.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS destination_objects (
        destination TEXT NOT NULL,
        object_key TEXT NOT NULL,
        size INTEGER NOT NULL DEFAULT 0,
        signature TEXT,
        modified_at_ms INTEGER,
        listed_seq INTEGER NOT NULL DEFAULT 0,
        changed_seq INTEGER NOT NULL DEFAULT 0,
        removed INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0, 1)),
        changed_at TEXT NOT NULL,
        PRIMARY KEY (destination, object_key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_destination_objects_changed ON destination_objects(destination, changed_seq, object_key)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_destination_objects_listed ON destination_objects(destination, removed, listed_seq)",
    ),
    // How each destination's outside changes are followed: the change
    // sequence, the feed's state and cursor, the listing in progress (its
    // sequence and next page) and the schedule of the next one.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS destination_feeds (
        destination TEXT PRIMARY KEY NOT NULL,
        seq INTEGER NOT NULL DEFAULT 0,
        feed_state TEXT NOT NULL CHECK (feed_state IN ('off', 'healthy', 'gap', 'failing')),
        feed_cursor TEXT,
        feed_error TEXT,
        feed_checked_at TEXT,
        listing_seq INTEGER,
        listing_cursor TEXT,
        listing_started_at TEXT,
        listed_at TEXT,
        next_listing_at TEXT,
        listing_error TEXT,
        objects INTEGER NOT NULL DEFAULT 0,
        checked_seq INTEGER NOT NULL DEFAULT 0,
        listing_base INTEGER,
        revision INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL
    )",
    ),
    // The library's page index (docs/adr/library-data-model.md, decision 8
    // and Consequences): one row per held top-level work, so list views
    // page one table instead of joining works, editions, listings and
    // holdings. A library-wide event consumer refreshes a work's row when
    // its editions or holdings change; `refreshed_at` is when that refresh
    // read the model, and a refresh never overwrites one that read later.
    // `formats` is the comma-joined set of what the work's editions are read
    // or listened to as (`WorkFormat`), `held_formats` those of them the
    // library has, each as `format:acquire_status:acquirable_editions`;
    // `acquire_status` the furthest state any edition reached.
    // `sort_series`, `length_minutes` and `purchased_at` are sort keys:
    // series then position (works with no series last), the longest held
    // edition's runtime (0 when unknown) and the newest purchase time
    // (empty when no store reported one). `acquirable_editions` counts the
    // held editions an acquire would still queue (not acquired, queued or
    // downloading), so the list offers Acquire beside an acquired one.
    // `facets_ready` is 1 once every
    // `library_work_facets` row of this refresh is written: a patron scope
    // admits only such rows, so a half-written refresh hides the work
    // rather than slipping it past an exclude rule.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS library_work_rows (
        work_id TEXT PRIMARY KEY NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('book', 'podcast')),
        title TEXT NOT NULL,
        sort_title TEXT NOT NULL,
        authors TEXT,
        sort_author TEXT NOT NULL,
        series TEXT,
        series_position TEXT,
        cover_edition_id TEXT,
        formats TEXT NOT NULL,
        held_formats TEXT NOT NULL,
        acquire_status TEXT NOT NULL CHECK (acquire_status IN ('not_acquired', 'queued', 'downloading', 'acquired', 'error')),
        edition_count INTEGER NOT NULL,
        holding_count INTEGER NOT NULL,
        added_at TEXT NOT NULL,
        sort_series TEXT NOT NULL,
        length_minutes INTEGER NOT NULL,
        purchased_at TEXT NOT NULL,
        refreshed_at TEXT NOT NULL,
        facets_ready INTEGER NOT NULL DEFAULT 0,
        acquirable_editions INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_rows_title ON library_work_rows(sort_title, work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_rows_author ON library_work_rows(sort_author, sort_title, work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_rows_added ON library_work_rows(added_at, work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_rows_series ON library_work_rows(sort_series, sort_title, work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_rows_purchased ON library_work_rows(purchased_at, work_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_rows_length ON library_work_rows(length_minutes, work_id)",
    ),
    // The page index's filter values: one row per value a held top-level
    // work has under a facet (author, narrator, series, genre, publisher,
    // source, library tag, collection, explicit, and each genre label as a source wrote it). `key` is the lower-cased value the filter matches; `value`
    // is how it is shown. Written with the work's `library_work_rows` row
    // and fenced by its `refreshed_at`; an unheld work has none.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS library_work_facets (
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        facet TEXT NOT NULL CHECK (facet IN ('author', 'narrator', 'series', 'genre', 'publisher', 'source', 'tag', 'collection', 'explicit', 'genre_label')),
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        PRIMARY KEY (work_id, facet, key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_library_work_facets_key ON library_work_facets(facet, key, work_id)",
    ),
    // What Discover reads of each work for a taste (`store::taste_rows`),
    // kept current work by work by the page index refresh so a taste build
    // reads these rows instead of every held work's model. `held` is 1
    // while the library holds the work; such a row carries the work's
    // taste title as JSON, `digest` its SHA-256 (hex) and `parts` how many
    // pieces it is cut into, `body` being the first. An unheld work keeps
    // an empty row (`held` 0) as the refresh fence: a write only replaces a
    // row whose `refreshed_at` is no later than its own. The `*held`
    // counter of `discover_input_revisions` moves in the batch that adds,
    // removes or changes a held row, and not when a refresh finds the same
    // digest; `rev` is what that counter read after the row's last such
    // change (0 for a row that never held a title), so a node that kept
    // the titles as of one counter value reads only the rows changed
    // since (`rev` above it) through the index.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS taste_work_rows (
        work_id TEXT PRIMARY KEY NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        held INTEGER NOT NULL,
        digest TEXT NOT NULL,
        parts INTEGER NOT NULL,
        refreshed_at TEXT NOT NULL,
        body TEXT NOT NULL,
        rev INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_taste_work_rows_rev ON taste_work_rows(rev)",
    ),
    // The later pieces of a taste title wider than one piece the database
    // plugin carries, written after the work's `taste_work_rows` row and
    // only while that row carries the writing refresh's `refreshed_at`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS taste_work_row_parts (
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (work_id, seq)
    )",
    ),
    // Held works whose taste row a write asked to refresh, written in the
    // batch of the write (`store::taste_rows`). A refresh of the work
    // removes the mark in the batch that writes its row, so a refresh that
    // failed after its write committed leaves the mark, and the heartbeat
    // refreshes the works marked longer than a minute ago. `marked_at` is
    // the latest marking write's time (the refresh stamp's format): a
    // refresh only removes a mark no later than its own stamp, so a write
    // made after the refresh started reading keeps its mark.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS taste_row_marks (
        work_id TEXT PRIMARY KEY NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        marked_at TEXT NOT NULL,
        token TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_taste_row_marks_marked ON taste_row_marks(marked_at)",
    ),
    // Library tags: labels an Administrator sets on a top-level work for
    // everyone (`source = 'admin'`), or read from a sidecar file
    // (`source = 'sidecar'`). `key` is the lower-cased tag a filter or a
    // patron scope matches; `value` is how it is shown. The page index
    // refresh copies them into `library_work_facets` as facet `tag`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS work_tags (
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        source TEXT NOT NULL CHECK (source IN ('admin', 'sidecar')),
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (work_id, source, key)
    )",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_work_tags_key ON work_tags(key, work_id)"),
    // One user's tags on a work, one row per tag, written with
    // `user_title_state.tags` so the library can filter by a tag. `tag_key`
    // is the lower-cased tag.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS user_work_tags (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        tag_key TEXT NOT NULL,
        tag TEXT NOT NULL,
        PRIMARY KEY (user_id, tag_key, work_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_user_work_tags_work ON user_work_tags(work_id)",
    ),
    // Finished page index builds by layout: a layout with no row has never
    // been built on this library, so the heartbeat queues a rebuild.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS library_index_builds (
        layout INTEGER PRIMARY KEY NOT NULL,
        finished_at TEXT NOT NULL
    )",
    ),
    // The live socket's revision reads take each table's newest change
    // stamp every couple of seconds; an index makes that a lookup.
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_jobs_updated ON jobs(updated_at)"),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_jobs_state_finished ON jobs(state, finished_at)",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_jobs_created ON jobs(created_at)"),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_event_deliveries_updated ON event_deliveries(updated_at)",
    ),
    MigrationOp::Schema(r"CREATE INDEX IF NOT EXISTS idx_users_updated ON users(updated_at)"),
    // Join a library: on a joining host, one sign-in in progress. The PKCE
    // verifier and node keys are sealed in `encrypted_secrets` (`kind =
    // library_join`); only the hash of `state` is stored here. Rows live
    // ten minutes. `allow_shared_branch` records that the operator offered to join
    // as a shared branch (the install was empty when the sign-in started).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS pending_joins (
        state_hash TEXT PRIMARY KEY NOT NULL,
        owner_origin TEXT NOT NULL,
        spki_pin TEXT,
        library_key TEXT NOT NULL,
        parent_library_id TEXT NOT NULL,
        library_name TEXT NOT NULL,
        branch_name TEXT NOT NULL,
        redirect_uri TEXT NOT NULL,
        allow_shared_branch INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL
    )",
    ),
    // Catalog lookup on a library (`control_plane::catalog_lookup`): one
    // question per branch node and work, pulled by the branch. `sent_at` is
    // when it last went out, `answered_at` when the branch answered (with
    // editions or "not here"); an answer older than a day is asked again.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS catalog_lookups (
        node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        asked_at TEXT NOT NULL,
        sent_at TEXT,
        answered_at TEXT,
        PRIMARY KEY (node_id, work_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_catalog_lookups_pending ON catalog_lookups(node_id, answered_at, asked_at)",
    ),
    // On a branch: members who keep their books out of what this branch
    // lists to the libraries it joined (listed by default).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS catalog_listing_optouts (
        user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL
    )",
    ),
    // On a clerk: the libraries this install holds a library card for
    // (`control_plane::clerk_links`). The card itself is sealed in
    // `encrypted_secrets` (`kind = clerk_card`); `state` turns
    // `signed_out` once the library ends the card. `person_user_id` is the
    // local user whose own state the card keeps in step with the
    // library's person (docs/adr/person-state.md), bound after sign-in.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS clerk_links (
        library_id TEXT PRIMARY KEY NOT NULL,
        origin TEXT NOT NULL,
        spki_pin TEXT,
        library_name TEXT NOT NULL,
        remote_user_id INTEGER NOT NULL,
        display_name TEXT,
        clerk_name TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('active', 'signed_out')),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        person_user_id INTEGER
    )",
    ),
    // On a branch: patron links (`control_plane::patron_links`). A patron
    // other than the person the branch's link binds links their own
    // account on a library this branch joined, so their own state follows
    // them there (docs/adr/person-state.md). The link's token is sealed in
    // `encrypted_secrets` (`kind = patron_card`); `state` turns
    // `signed_out` once the library ends it or the branch leaves. One
    // account on a library is linked by one patron at most: the library
    // keeps one queue per account and branch, which two readers would
    // split between them.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS patron_links (
        library_id TEXT NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        remote_user_id INTEGER NOT NULL,
        display_name TEXT,
        state TEXT NOT NULL CHECK (state IN ('active', 'signed_out')),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (library_id, user_id),
        UNIQUE (library_id, remote_user_id)
    )",
    ),
    // On a branch (each active link) or a clerk (each library card): the
    // books of each library, one row per edition (`control_plane::window_books`),
    // keyed by the library id. Rows are dropped by code when the
    // link or card goes, not by a foreign key, since either kind of link
    // can own them. `work_ref` is the library's
    // own grouping key, `local_work_id` the work of this library the
    // identifiers reach (if any); `seen_at` is the stamp of the read that
    // last named the row, and a finished read drops rows it did not name.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS window_books (
        parent_library_id TEXT NOT NULL,
        store TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        product_id TEXT NOT NULL,
        work_ref TEXT NOT NULL,
        local_work_id TEXT,
        parts_version TEXT NOT NULL,
        seen_at TEXT NOT NULL,
        PRIMARY KEY (parent_library_id, store, marketplace, product_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_window_books_seen ON window_books(parent_library_id, seen_at)",
    ),
    // Each window book's edition and identifiers as the library sent them
    // (JSON), cut into pieces no wider than the database's cell limit and
    // joined again in `seq` order. Every write adds a new `version`; its
    // row names the version to read only once all of its pieces are in,
    // and pieces no row names are dropped when a read finishes.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS window_book_parts (
        parent_library_id TEXT NOT NULL,
        store TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        product_id TEXT NOT NULL,
        version TEXT NOT NULL,
        seq INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (parent_library_id, store, marketplace, product_id, version, seq)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_window_book_parts_version ON window_book_parts(parent_library_id, version)",
    ),
    // On a branch: the branch owner's books acquired for a library it
    // joined and imported into this library as well
    // (`control_plane::link_imports`), one row per library and store
    // identity, so the catalog sync never sends a library a book it
    // acquired itself. `marketplace` and `product_id` are stored as
    // `store_listings` stores them.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS link_imports (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        library_id TEXT NOT NULL,
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        product_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (library_id, plugin_key, account_id, marketplace, product_id),
        FOREIGN KEY (plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // On a branch: the files a host job copied to this install's own
    // destinations for a library it joined (`control_plane::link_copies`),
    // one row per destination and key. A copy refuses a key another title
    // holds instead of overwriting it, and a copy whose attempt never
    // finished (`copying`, the daemon stopped mid-title) is removed on the
    // next start. `title_ref` is the title's call number on that library
    // (its edition), else its holding id there; `replaced` is 1 when the
    // attempt took over a kept copy of the same title.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS link_copy_files (
        destination TEXT NOT NULL,
        storage_key TEXT NOT NULL,
        library_id TEXT NOT NULL,
        title_ref TEXT NOT NULL,
        writer TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('copying', 'kept')),
        replaced INTEGER NOT NULL DEFAULT 0,
        written_at TEXT NOT NULL,
        PRIMARY KEY (destination, storage_key)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_link_copy_files_writer ON link_copy_files(writer)",
    ),
    // On a branch: books a library it joined asked for through an
    // interlibrary request (`control_plane::branch_requests`), one row per
    // library and store identity, so the catalog sync sends that library
    // the book although it is a member's and not the owner's.
    // `marketplace` and `product_id` are stored as `store_listings` stores
    // them.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS link_requests (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        library_id TEXT NOT NULL,
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        marketplace TEXT NOT NULL,
        product_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (library_id, plugin_key, account_id, marketplace, product_id),
        FOREIGN KEY (plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // Last claimed fire per plugin cron schedule (`control_plane::cron_fires`).
    // `claim` is the token of the batch that last moved the cursor; the job
    // insert in that batch selects only while the token is still there.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_cron_cursors (
        plugin_instance_id TEXT NOT NULL,
        cron TEXT NOT NULL,
        last_fire_ms INTEGER NOT NULL,
        claim TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_instance_id, cron),
        FOREIGN KEY (plugin_instance_id) REFERENCES plugin_instances(plugin_instance_id)
    )",
    ),
    // One change counter per live-socket topic, bumped in the same batch as
    // every write to the topic's table (`control_plane::live`).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS live_topic_revisions (
        topic TEXT PRIMARY KEY NOT NULL,
        revision INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO live_topic_revisions (topic, revision) VALUES
        ('library', 0), ('jobs', 0), ('deliveries', 0), ('nodes', 0), ('config', 0),
        ('consents', 0), ('libraries', 0), ('users', 0), ('discover', 0)",
    ),
    // The newest sign-in of a single-keeper store account that crossed
    // each share (`control_plane::keeper`): on a library, the revision its
    // keeper branch (`peer = node:<id>`) last pushed and this library
    // applied; on the keeper branch, the revision it last pushed up the
    // link (`peer = link:<library_id>`). A push applies only above it.
    // On a library's `node:` row, `refresh_wanted_at` is when one of its
    // own guest calls found the kept sign-in expired and could not refresh
    // it there (`refresh_kept_elsewhere`): the keeper reads it over the
    // link and refreshes at once. A push that applies clears it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_credential_revisions (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        peer TEXT NOT NULL,
        revision INTEGER NOT NULL,
        observed INTEGER NOT NULL DEFAULT 0,
        refresh_wanted_at TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, peer),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // How fast the host may download from each store account
    // (`store::pacing`, `docs/internals/jobs.md#download-pacing`): the
    // operator's override of the storefront's declared `[acquire]` pace
    // (`pace_mode` `default`, `custom` or `unlimited`; a `custom` field left
    // NULL keeps the storefront's value), and the end of the cool-down the
    // store asked for with `rateLimited` (Unix ms; NULL or past for none).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_pace (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        pace_mode TEXT NOT NULL DEFAULT 'default' CHECK (pace_mode IN ('default', 'custom', 'unlimited')),
        downloads_per_day INTEGER,
        min_gap_seconds INTEGER,
        cooldown_until_ms INTEGER,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // Whether each account's owner lets the plugin use an outside service
    // (`store::account_permissions`,
    // `docs/server/stores.md#outside-services`), per permission the plugin
    // declares: the service as the owner is shown it, a random id of the
    // question, new for each service, and the answer (1 allowed, 0 refused,
    // NULL while unanswered), with the portal identity that gave it: it
    // counts only while that identity is linked to the account. A row
    // appears the first time a download needs the service.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_permissions (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        permission TEXT NOT NULL,
        service TEXT NOT NULL,
        question TEXT NOT NULL,
        allowed INTEGER CHECK (allowed IN (0, 1)),
        answered_by INTEGER,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, permission),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // Each download that reached a store, per account (`store::pacing`):
    // the rolling-24-hour budget counts these rows. `paced` is 1 for a
    // download the host started itself, 0 for one a person started by
    // hand (counted, never held). Rows older than two days are pruned when
    // the account records its next download.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_downloads (
        id TEXT PRIMARY KEY NOT NULL,
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        started_at_ms INTEGER NOT NULL,
        job_id TEXT,
        paced INTEGER NOT NULL DEFAULT 0,
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_account_downloads_account ON account_downloads(plugin_key, account_id, started_at_ms)",
    ),
    // Units a metadata provider spent on each account per UTC day
    // (`store::usage`, `docs/plugins/metadata.md#lookup-accounts`): the host
    // charges each call's declared cost before it asks the provider, and
    // refuses the call once `[metadata]`'s daily share is spent. `day` is
    // the UTC date (`YYYY-MM-DD`); rows of past days are pruned as the
    // account charges a new day.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_usage (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        day TEXT NOT NULL,
        units INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, day),
        FOREIGN KEY(plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // How far one person has listened to one edition (the built-in
    // player, `docs/adr/playback.md`): a position on the edition's
    // timeline, the runtime the last player reported, and whether they
    // reached its end. Keyed by person and edition, so two recordings of
    // one book keep separate positions; "finished" for the book as a whole
    // is `user_title_state.is_finished`, set in the same batch.
    // `position_changed_at` is when the position was last written, or the
    // store's own change time for a position the store sync pulled (its
    // last-writer-wins order); `NULL` until a position is written.
    // `language` is the language of the recording the position was
    // measured on (normalized, `en`), `''` when the files have one stream
    // or none was chosen: a file with a stream per language has a
    // timeline per language.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_progress (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        position_ms INTEGER NOT NULL DEFAULT 0,
        duration_ms INTEGER,
        is_finished INTEGER NOT NULL DEFAULT 0,
        started_at TEXT NOT NULL,
        finished_at TEXT,
        updated_at TEXT NOT NULL,
        position_changed_at TEXT,
        language TEXT NOT NULL DEFAULT '',
        lead_in_cut_ms INTEGER,
        tail_cut_ms INTEGER,
        PRIMARY KEY (user_id, edition_id)
    )",
    ),
    // Continue listening reads one person's rows, most recent first.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_progress_recent ON edition_progress(user_id, updated_at)",
    ),
    // The furthest place one person has heard in one edition, a row per
    // language since each has its own timeline (`''` as in
    // `edition_progress`). Going back or starting over never lowers it.
    // The cut is that of the copy `furthest_ms` was measured on, `NULL`
    // when unknown; it changes only together with the place.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS playback_furthest (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        language TEXT NOT NULL DEFAULT '',
        furthest_ms INTEGER NOT NULL,
        lead_in_cut_ms INTEGER,
        tail_cut_ms INTEGER,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (user_id, edition_id, language)
    )",
    ),
    // Who has heard how much of one book, across its patrons.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_playback_furthest_edition ON playback_furthest(edition_id, user_id)",
    ),
    // One stretch of listening on one player. The row is also the leave to
    // stream the edition's files from `destination` on `serving_node_id`:
    // every stream request checks the person's right to the edition again
    // and that the files are still the ones `files_digest` was made from.
    // Closed sessions stay as listening history. `language` is the
    // language the session plays (normalized, `en`) when its files hold a
    // stream per language, else `''`. `run_from_ms` is where the part
    // being heard without a jump began: the furthest place heard moves only
    // past a place the person listened up to, not one they skipped to.
    // `run_skipped_ms` is how much of that part they passed faster than a
    // player plays, which may only be a little in all.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS playback_sessions (
        id TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        serving_node_id TEXT NOT NULL,
        destination TEXT NOT NULL,
        files_digest TEXT NOT NULL,
        client_kind TEXT NOT NULL CHECK (client_kind IN ('web', 'desktop', 'app')),
        client_name TEXT NOT NULL DEFAULT '',
        start_position_ms INTEGER NOT NULL DEFAULT 0,
        position_ms INTEGER NOT NULL DEFAULT 0,
        listened_ms INTEGER NOT NULL DEFAULT 0,
        started_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        closed_at TEXT,
        language TEXT NOT NULL DEFAULT '',
        lead_in_cut_ms INTEGER,
        tail_cut_ms INTEGER,
        run_from_ms INTEGER NOT NULL DEFAULT 0,
        run_skipped_ms INTEGER NOT NULL DEFAULT 0
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_playback_sessions_user ON playback_sessions(user_id, started_at)",
    ),
    // The books a person put up next in the player, a book once each,
    // `place` 0 first. The whole list is written at a time.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS playback_queue (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        place INTEGER NOT NULL,
        PRIMARY KEY (user_id, work_id)
    )",
    ),
    // When each person listened, by quarter hour: `slot` is the Unix time in
    // seconds over 900, so the days of any time zone can be added up from
    // whole rows. `session_id` is the play session that heard it, or
    // `<source>:<id>` for one another program kept (an app that played
    // offline, an Audiobookshelf server); such a session is written again
    // as a whole when it is reported again.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listening_slots (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        session_id TEXT NOT NULL,
        slot INTEGER NOT NULL,
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        listened_ms INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (session_id, user_id, slot)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_listening_slots_user ON listening_slots(user_id, slot)",
    ),
    // What a patron set for their listening stats: the time zone their days
    // are counted in, their goal for the year (`goal_kind` with
    // `goal_target` books or hours, both `NULL` with no goal), and when
    // they answered the note that patrons see each other's listening.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listening_settings (
        user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        time_zone TEXT,
        goal_kind TEXT CHECK (goal_kind IN ('books', 'hours')),
        goal_target INTEGER,
        notice_seen_at TEXT,
        updated_at TEXT NOT NULL
    )",
    ),
    // How far each integration's listening history was read: `cursor` is
    // the plugin's own mark after the last page stored, `people` a digest
    // of who was linked to a patron when the pass that began at `since`
    // started.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS listening_history_reads (
        provider TEXT PRIMARY KEY NOT NULL,
        cursor TEXT NOT NULL DEFAULT '',
        people TEXT NOT NULL DEFAULT '',
        since TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    // Places a person marked in an edition, listed in timeline order.
    // `language` is the language of the recording the place was marked in
    // (`''` as in `edition_progress`): each language has its own timeline.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS bookmarks (
        id TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        position_ms INTEGER NOT NULL,
        language TEXT NOT NULL DEFAULT '',
        title TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_bookmarks_place ON bookmarks(user_id, edition_id, position_ms)",
    ),
    // The `playback` live topic: someone's progress or bookmarks changed.
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO live_topic_revisions (topic, revision) VALUES ('playback', 0)",
    ),
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO live_topic_revisions (topic, revision) VALUES ('notifications', 0)",
    ),
    // The `accounts` live topic: a store account was connected or
    // disconnected.
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO live_topic_revisions (topic, revision) VALUES ('accounts', 0)",
    ),
    // The `theme` live topic: the library's look changed.
    MigrationOp::Data(
        r"INSERT OR IGNORE INTO live_topic_revisions (topic, revision) VALUES ('theme', 0)",
    ),
    // Notifications (`store::notifications`, `docs/adr/notifications.md`).
    // A destination is where a notifier instance sends: a library channel
    // the instance's own settings point at (`user_id` NULL, no address) or
    // one patron's personal address (the fields the notifier's
    // `[[notifier.address_fields]]` declare). An address can hold a secret
    // (a webhook link), so it is sealed with the library key. Consecutive
    // permanent failures are counted, and the destination is paused after too
    // many; a personal one is also paused when its service reports a
    // permanent bounce or a spam complaint, unless the message was older than
    // `resumed_at`, when someone last resumed it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_destinations (
        id TEXT PRIMARY KEY NOT NULL,
        plugin_instance_id TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('channel', 'personal')),
        user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
        label TEXT NOT NULL,
        address_sealed TEXT NOT NULL DEFAULT '',
        address_nonce TEXT NOT NULL DEFAULT '',
        failure_count INTEGER NOT NULL DEFAULT 0,
        paused_at TEXT,
        paused_reason TEXT,
        resumed_at TEXT,
        last_place TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_destinations_user ON notify_destinations(user_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_destinations_instance ON notify_destinations(plugin_instance_id)",
    ),
    // Administrators' routing of operational types: each row sends a type
    // to one channel destination at or above a minimum severity.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_routes (
        notification_type TEXT NOT NULL,
        destination_id TEXT NOT NULL REFERENCES notify_destinations(id) ON DELETE CASCADE,
        min_severity TEXT NOT NULL DEFAULT 'info' CHECK (min_severity IN ('info', 'warning', 'critical')),
        created_at TEXT NOT NULL,
        PRIMARY KEY (notification_type, destination_id)
    )",
    ),
    // Administrators' routing of operational types to the built-in "In
    // app" target: each row puts a type in the inbox of every active Owner
    // and Administrator at or above a minimum severity. The API shows it as
    // a route to the reserved destination id `in-app`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_inbox_routes (
        notification_type TEXT PRIMARY KEY NOT NULL,
        min_severity TEXT NOT NULL DEFAULT 'info' CHECK (min_severity IN ('info', 'warning', 'critical')),
        created_at TEXT NOT NULL
    )",
    ),
    // A fresh revision per replacement of one type's routes, written in the
    // replacement's batch, so routing can check that its reads of
    // `notify_routes` and `notify_inbox_routes` saw one configuration.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_route_revisions (
        notification_type TEXT PRIMARY KEY NOT NULL,
        revision TEXT NOT NULL
    )",
    ),
    // Which notifier instances patrons may use for each patron type, and
    // whether a patron who has not chosen gets it there by default.
    // `min_role` is the lowest role the offer is open to.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_patron_offers (
        notification_type TEXT NOT NULL,
        plugin_instance_id TEXT NOT NULL,
        default_on INTEGER NOT NULL DEFAULT 0,
        min_role TEXT NOT NULL DEFAULT 'member' CHECK (min_role IN ('member', 'administrator', 'owner')),
        created_at TEXT NOT NULL,
        PRIMARY KEY (notification_type, plugin_instance_id)
    )",
    ),
    // One patron's choice for one patron type: on or off, and (in
    // `notify_patron_targets`) the personal destinations it goes to. With
    // no row the administrators' defaults apply.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_patron_prefs (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        notification_type TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (user_id, notification_type)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_patron_targets (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        notification_type TEXT NOT NULL,
        destination_id TEXT NOT NULL REFERENCES notify_destinations(id) ON DELETE CASCADE,
        PRIMARY KEY (user_id, notification_type, destination_id)
    )",
    ),
    // Every notification the router accepted, rendered once: the copy each
    // destination's send job delivers and the inbox shows. `source` is
    // empty for the host's own types and the raising plugin's id otherwise;
    // `user_id` is the patron a patron-audience notification is for.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notifications (
        id TEXT PRIMARY KEY NOT NULL,
        notification_type TEXT NOT NULL,
        audience TEXT NOT NULL CHECK (audience IN ('operational', 'patron', 'account')),
        severity TEXT NOT NULL CHECK (severity IN ('info', 'warning', 'critical')),
        title TEXT NOT NULL,
        body_text TEXT NOT NULL,
        link_path TEXT,
        fields_json TEXT NOT NULL DEFAULT '[]',
        group_key TEXT,
        alert_action TEXT NOT NULL DEFAULT 'none' CHECK (alert_action IN ('none', 'trigger', 'resolve')),
        alert_key TEXT,
        source TEXT NOT NULL DEFAULT '',
        user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notifications_created ON notifications(created_at)",
    ),
    // The works a notice of new books announces, so none is announced twice
    // and another plugin that posts to the same channel can be told. `work_id` is no foreign key: the
    // record of what was said outlives a work that is removed.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notification_works (
        notification_id TEXT NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL,
        PRIMARY KEY (notification_id, work_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notification_works_work ON notification_works(work_id)",
    ),
    // The delivery log: one row per notification and destination, written
    // by the router and finished by that row's `notify_send` job. `state`
    // is what the submission came to; `report` is what the notifier's
    // service said about the message later, for the notifiers that hear
    // back. `ambiguous_attempts` counts the sends that ended with no answer.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_deliveries (
        id TEXT PRIMARY KEY NOT NULL,
        notification_id TEXT NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
        destination_id TEXT NOT NULL REFERENCES notify_destinations(id) ON DELETE CASCADE,
        plugin_instance_id TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'accepted', 'delivered', 'ambiguous', 'failed', 'dropped')),
        attempts INTEGER NOT NULL DEFAULT 0,
        ambiguous_attempts INTEGER NOT NULL DEFAULT 0,
        provider_id TEXT,
        place TEXT,
        message_id TEXT,
        report TEXT CHECK (report IS NULL OR report IN ('delayed', 'delivered', 'bounced', 'complaint')),
        report_code TEXT,
        reported_at TEXT,
        reason TEXT,
        job_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_deliveries_notification ON notify_deliveries(notification_id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_deliveries_state ON notify_deliveries(state, created_at)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_deliveries_destination ON notify_deliveries(destination_id, created_at)",
    ),
    // One notifier's page of the log, newest first.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_deliveries_instance ON notify_deliveries(plugin_instance_id, created_at)",
    ),
    // What became of each recipient of a delivery to several (a channel
    // that mails a list). `recipient` is the notifier's own key and `label`
    // a masked name; no address is stored.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_delivery_recipients (
        delivery_id TEXT NOT NULL REFERENCES notify_deliveries(id) ON DELETE CASCADE,
        recipient TEXT NOT NULL,
        label TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('accepted', 'delivered', 'ambiguous', 'deferred', 'rejected')),
        ambiguous_attempts INTEGER NOT NULL DEFAULT 0,
        code TEXT,
        report TEXT CHECK (report IS NULL OR report IN ('delayed', 'delivered', 'bounced', 'complaint')),
        report_code TEXT,
        reported_at TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (delivery_id, recipient)
    )",
    ),
    // Delivery reports already applied, so a service that repeats one (or a
    // webhook handled twice) changes nothing. The event id is kept as its
    // SHA-256; `batch_id` names the write that recorded it, which the rest
    // of that write is conditioned on.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_report_events (
        plugin_instance_id TEXT NOT NULL,
        event_hash TEXT NOT NULL,
        batch_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (plugin_instance_id, event_hash)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_report_events_created ON notify_report_events(created_at)",
    ),
    // Every id a service or its notifier gave a message, by attempt: each may
    // get its own, and a report may be about any of them. `recipients` is a
    // JSON list of the keys the attempt handed the message over for, NULL
    // when it was for everyone. `owner_id` is a
    // `notify_deliveries` or `account_mail` id; a row left behind by a
    // deleted owner matches nothing until it is pruned.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_sent_ids (
        plugin_instance_id TEXT NOT NULL,
        sent_id TEXT NOT NULL,
        owner_id TEXT NOT NULL,
        attempt INTEGER NOT NULL,
        recipients TEXT,
        created_at TEXT NOT NULL,
        PRIMARY KEY (plugin_instance_id, sent_id, owner_id, attempt)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_sent_ids_created ON notify_sent_ids(created_at)",
    ),
    // The in-app inbox: every patron-audience notification reaches its
    // patron here whatever else they set up.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS notify_inbox (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        notification_id TEXT NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
        read_at TEXT,
        created_at TEXT NOT NULL,
        PRIMARY KEY (user_id, notification_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_inbox_user ON notify_inbox(user_id, created_at)",
    ),
    // Deleting a notification finds its inbox rows by this column.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_notify_inbox_notification ON notify_inbox(notification_id)",
    ),
    // What the administrators allow the library to record about what its
    // recommendations led to; no row is the default (links yes, opens no).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_settings (
        id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
        visits INTEGER NOT NULL,
        opens INTEGER NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    // One patron's own permission for it; no row is no to all three.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_consents (
        user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        visits INTEGER NOT NULL DEFAULT 0,
        taste INTEGER NOT NULL DEFAULT 0,
        opens INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL
    )",
    ),
    // One place in one campaign run that showed a consenting patron a page.
    // `shown_at` is when the message went out (or the shelf was used) and
    // `visited_at` the first confirmed visit; `visit_batch` names the write
    // that recorded it, which the rest of that write is conditioned on.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_exposures (
        id TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        surface TEXT NOT NULL CHECK (surface IN ('email', 'discover')),
        campaign TEXT NOT NULL,
        run TEXT NOT NULL,
        placement TEXT NOT NULL,
        landing TEXT NOT NULL,
        created_at TEXT NOT NULL,
        shown_at TEXT,
        shown_batch TEXT,
        visited_at TEXT,
        visit_batch TEXT,
        UNIQUE (user_id, campaign, run, placement)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_engagement_exposures_created ON engagement_exposures(created_at)",
    ),
    // The works a place showed: the book of a book page, the new titles of
    // a series page.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_exposure_works (
        exposure_id TEXT NOT NULL REFERENCES engagement_exposures(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL,
        PRIMARY KEY (exposure_id, work_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_engagement_exposure_works_work ON engagement_exposure_works(work_id)",
    ),
    // What a patron did with a work after a visit, counted once each
    // whichever visit came last.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_conversions (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('wishlist', 'acquisition', 'started', 'finished')),
        exposure_id TEXT NOT NULL REFERENCES engagement_exposures(id) ON DELETE CASCADE,
        batch_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (user_id, work_id, kind)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_engagement_conversions_exposure ON engagement_conversions(exposure_id)",
    ),
    // Totals of one campaign run. They name nobody and outlive the rows
    // they were counted from.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_totals (
        campaign TEXT NOT NULL,
        run TEXT NOT NULL,
        surface TEXT NOT NULL CHECK (surface IN ('email', 'discover')),
        first_at TEXT NOT NULL,
        patrons INTEGER NOT NULL DEFAULT 0,
        exposures INTEGER NOT NULL DEFAULT 0,
        visits INTEGER NOT NULL DEFAULT 0,
        wishes INTEGER NOT NULL DEFAULT 0,
        acquisitions INTEGER NOT NULL DEFAULT 0,
        starts INTEGER NOT NULL DEFAULT 0,
        finishes INTEGER NOT NULL DEFAULT 0,
        open_patrons INTEGER NOT NULL DEFAULT 0,
        open_images INTEGER NOT NULL DEFAULT 0,
        opens INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (campaign, run, surface)
    )",
    ),
    // Which patrons a run sent an open image, so that it says how many it is
    // about. Which image went to whom is not kept.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_open_patrons (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        campaign TEXT NOT NULL,
        run TEXT NOT NULL,
        batch_id TEXT NOT NULL,
        sent_on TEXT NOT NULL,
        PRIMARY KEY (user_id, campaign, run)
    )",
    ),
    // Open images sent, so each counts once. The nonce is random and kept
    // as its SHA-256; nothing here or elsewhere says whose message it was in.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS engagement_open_images (
        nonce_hash TEXT PRIMARY KEY NOT NULL,
        campaign TEXT NOT NULL,
        run TEXT NOT NULL,
        opened_batch TEXT,
        expires_on TEXT NOT NULL
    )",
    ),
    // Account mail (`store::account_mail`, ADR decisions 5 and 6): the
    // notifier instance the administrators chose for it, and when a test
    // message through it was last delivered.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_mail_settings (
        id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
        plugin_instance_id TEXT NOT NULL,
        tested_at TEXT,
        updated_at TEXT NOT NULL
    )",
    ),
    // One row per account-mail message and its delivery. The link's token
    // is minted by the send job when it sends and only its hash is kept
    // (in `claim_tickets` or `email_verifications`), so no link is stored
    // here or anywhere else. `requested_by` is the Administrator who asked
    // for an invite, named in its subject, or the account a recovery alert
    // is about; empty when the library sent it on its own or that account
    // is gone.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS account_mail (
        id TEXT PRIMARY KEY NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('test', 'invite', 'verify_email', 'password_reset', 'password_changed', 'recovery_started', 'recovery_completed', 'recovery_alert')),
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        address TEXT NOT NULL,
        plugin_instance_id TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'accepted', 'delivered', 'ambiguous', 'failed', 'dropped')),
        attempts INTEGER NOT NULL DEFAULT 0,
        ambiguous_attempts INTEGER NOT NULL DEFAULT 0,
        provider_id TEXT,
        message_id TEXT,
        report TEXT CHECK (report IS NULL OR report IN ('delayed', 'delivered', 'bounced', 'complaint')),
        report_code TEXT,
        reported_at TEXT,
        reason TEXT,
        job_id TEXT,
        requested_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_account_mail_state ON account_mail(state, created_at)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_account_mail_created ON account_mail(created_at, id)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_account_mail_user ON account_mail(user_id, created_at)",
    ),
    // The live verification link of each user's email address: hashed,
    // single use, 24 hours, and voided by the next one.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS email_verifications (
        token_hash TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL UNIQUE REFERENCES users(id) ON DELETE CASCADE,
        email TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    // The live password-reset link of each user (ADR decision 7): hashed,
    // single use, 30 minutes, voided by the next one, and only for the
    // verified address it was sent to.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS password_resets (
        token_hash TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL UNIQUE REFERENCES users(id) ON DELETE CASCADE,
        email TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    // A user's unused second-factor recovery codes (ADR decision 8): the
    // selector as shown, the secret as an Argon2id hash. A used code is
    // deleted, and a new set replaces the old one.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS recovery_codes (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        selector TEXT NOT NULL,
        code_hash TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (user_id, selector)
    )",
    ),
    // The library's delayed self-recovery policy (ADR decision 8): how
    // many days a recovery without a second factor waits before it
    // completes, for Members and for Administrators and Owners; 0 turns
    // delayed recovery off for those roles, so only an administrator's
    // approval completes it. No row means the defaults, 3 and 7 days.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS recovery_policy (
        id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
        member_delay_days INTEGER NOT NULL CHECK (member_delay_days >= 0),
        administrator_delay_days INTEGER NOT NULL CHECK (administrator_delay_days >= 0),
        updated_at TEXT NOT NULL
    )",
    ),
    // A user's pending recovery (ADR decision 8), started from a reset
    // link by a patron who lost every second factor and recovery code:
    // the new password's Argon2id hash, applied when an administrator
    // approves or, for delayed recovery, at `completes_at` (empty while
    // only an administrator can complete it). `email` is the verified
    // address the reset link went to; the recovery's notices go there and
    // it completes only while the user still has it, verified. `role` is
    // the role `completes_at` was computed for: the wait completes it only
    // while the account still has that role, so a role change since leaves
    // it to an administrator's approval. `owners_alerted_at` records that the other Owners were told (empty
    // until then, so a failed alert is sent again), and `alert_claimed_at`
    // the sweep that is telling them.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS recovery_requests (
        user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        password_hash TEXT NOT NULL,
        email TEXT NOT NULL,
        role TEXT NOT NULL,
        started_at TEXT NOT NULL,
        completes_at TEXT,
        last_notice_at TEXT,
        owners_alerted_at TEXT,
        alert_claimed_at TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_recovery_requests_completes ON recovery_requests(completes_at)",
    ),
    // The cancel links of a user's pending recovery, one per notice, as
    // hashes: any of them cancels it without signing in, and they all go
    // when the recovery ends.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS recovery_cancels (
        token_hash TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_recovery_cancels_user ON recovery_cancels(user_id)",
    ),
    // A recovery-completed notice the library still owes (ADR decision 8),
    // written by the batch that completes the recovery so the notice is
    // sent at least once: the sender deletes the row once the mail queue
    // took the notice, and the recovery sweep sends the rows left over.
    // `claimed_at` is the sender holding it, so two senders do not both
    // send it while the claim is fresh.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS recovery_notices (
        user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        email TEXT NOT NULL,
        completed_at TEXT NOT NULL,
        claimed_at TEXT
    )",
    ),
    // A chapter list, stored once and named by the SHA-256 of its
    // canonical encoding (`store::chapters`). The row is written in the
    // last batch of a list's write, after every entry, so a list with a
    // row here is complete; `chapter_count` says how many entries it has.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS chapter_lists (
        digest TEXT PRIMARY KEY NOT NULL,
        chapter_count INTEGER NOT NULL,
        created_at TEXT NOT NULL
    )",
    ),
    // One chapter of a stored list, in pre-order: a chapter at `depth`
    // n + 1 is nested under the nearest earlier chapter at `depth` n.
    // `start_ms` is milliseconds from the start of the edition's timeline.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS chapter_list_entries (
        digest TEXT NOT NULL,
        position INTEGER NOT NULL,
        start_ms INTEGER NOT NULL,
        depth INTEGER NOT NULL,
        title TEXT NOT NULL,
        PRIMARY KEY (digest, position)
    )",
    ),
    // One source's value for one field of one subject
    // (`docs/adr/metadata-claims-and-file-sync.md`, decision 1). Chapters
    // of an edition are the first field. There is one current claim per
    // subject, field, source and language; `revision` is the subject's
    // claim counter when the claim last changed, never a clock, and
    // decides which edit is newest. `quality` places a machine source in
    // the field's ranking (how a provider found the edition, whether a
    // store's markers are chapters or tracks). `runtime_ms` is the length
    // of the timeline the value was measured on, `input_digest` the value
    // a processed claim was derived from. An Administrator pins at most
    // one claim per subject and field (`pinned_at`).
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS metadata_claims (
        subject_kind TEXT NOT NULL CHECK (subject_kind IN ('edition')),
        subject_id TEXT NOT NULL,
        field TEXT NOT NULL CHECK (field IN ('chapters', 'cover')),
        source_kind TEXT NOT NULL CHECK (source_kind IN ('person', 'outside_edit', 'processed', 'provider', 'listing', 'file', 'part_names')),
        source_id TEXT NOT NULL DEFAULT '',
        locale TEXT NOT NULL DEFAULT '',
        quality TEXT NOT NULL DEFAULT '' CHECK (quality IN ('', 'strong_accurate', 'strong_estimated', 'weak', 'chapters', 'tracks', 'unknown')),
        value_digest TEXT NOT NULL,
        runtime_ms INTEGER,
        input_digest TEXT,
        revision INTEGER NOT NULL,
        pinned_at TEXT,
        pinned_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
        created_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (subject_kind, subject_id, field, source_kind, source_id, locale)
    )",
    ),
    // Where an edition's chapters resolved to, per language: the winning
    // claim's list (`digest`, a `chapter_lists` row), its source and the
    // timeline it was measured on. `locale` is the language of that
    // timeline: empty for the edition's own language, else the normalized
    // language of another stream its files carry (two narrations never
    // share timings). `revision` is the highest claim revision the
    // resolver read, so a resolution computed from older claims never
    // overwrites a newer one. No row means the edition has no chapters in
    // that language.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_chapters (
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        locale TEXT NOT NULL DEFAULT '',
        digest TEXT NOT NULL,
        source_kind TEXT NOT NULL CHECK (source_kind IN ('person', 'outside_edit', 'processed', 'provider', 'listing', 'file', 'part_names')),
        source_id TEXT NOT NULL DEFAULT '',
        runtime_ms INTEGER,
        revision INTEGER NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (edition_id, locale)
    )",
    ),
    // A cover's perceptual hash (`docs/adr/cover-fingerprints.md`), keyed
    // by the SHA-256 of the image it was computed from. `fingerprint` is
    // the 64-bit hash stored as a signed integer; `band0` to `band3` are its
    // four 16-bit bands, lowest bits first, each indexed, so near-duplicates
    // (at most three bits apart share a band) are found by equality alone.
    // `width` and `height` are the decoded image's size in pixels.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS cover_fingerprints (
        image_sha256 TEXT PRIMARY KEY NOT NULL,
        fingerprint INTEGER NOT NULL,
        band0 INTEGER NOT NULL CHECK (band0 >= 0 AND band0 < 65536),
        band1 INTEGER NOT NULL CHECK (band1 >= 0 AND band1 < 65536),
        band2 INTEGER NOT NULL CHECK (band2 >= 0 AND band2 < 65536),
        band3 INTEGER NOT NULL CHECK (band3 >= 0 AND band3 < 65536),
        width INTEGER NOT NULL CHECK (width > 0),
        height INTEGER NOT NULL CHECK (height > 0),
        computed_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_cover_fingerprints_band0 ON cover_fingerprints(band0)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_cover_fingerprints_band1 ON cover_fingerprints(band1)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_cover_fingerprints_band2 ON cover_fingerprints(band2)",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_cover_fingerprints_band3 ON cover_fingerprints(band3)",
    ),
    // Which image a cover address served when it was last processed:
    // `url_sha256` is the SHA-256 of the address (the cover cache's key),
    // `image_sha256` the `cover_fingerprints` row of what it served, as of
    // `seen_at`. A cover that changes behind the same address moves the row.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS cover_sources (
        url_sha256 TEXT PRIMARY KEY NOT NULL,
        image_sha256 TEXT NOT NULL,
        seen_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_cover_sources_image ON cover_sources(image_sha256)",
    ),
    // What a book's own files said against what the acquire expected
    // (`docs/adr/audio-streams.md`, decision 5): one row per edition and
    // checked source (`delivery` for a store's delivered files, `upload`
    // for an upload batch), with the verdict and, for a mismatch, the
    // comma-separated reasons in a fixed order. A mismatch flags the
    // edition for review until an Administrator marks it reviewed
    // (`reviewed_at`); a later check that finds something else clears the
    // mark.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_evidence_checks (
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        source_kind TEXT NOT NULL CHECK (source_kind IN ('delivery', 'upload')),
        source_id TEXT NOT NULL,
        verdict TEXT NOT NULL CHECK (verdict IN ('consistent', 'inconclusive', 'mismatch')),
        reasons TEXT NOT NULL DEFAULT '',
        checked_at TEXT NOT NULL,
        reviewed_at TEXT,
        reviewed_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
        PRIMARY KEY (edition_id, source_kind, source_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_evidence_checks_verdict ON edition_evidence_checks(verdict, reviewed_at)",
    ),
    // Passwords a patron makes in Account settings for one player app
    // that has only a username and password box (`docs/adr/player-api.md`).
    // Each is generated by the host with at least 100 bits of entropy and
    // shown once, so only its SHA-256 is kept, looked up directly. The
    // account password is never accepted by `/player/login`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS player_passwords (
        id TEXT PRIMARY KEY NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        label TEXT NOT NULL,
        password_hash TEXT NOT NULL UNIQUE,
        created_at TEXT NOT NULL,
        last_used_at TEXT
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_player_passwords_user ON player_passwords(user_id)",
    ),
    // A player library card: a `player` row in `portal_sessions` (so the
    // patron sees and revokes it in their session list) and how it was
    // signed in to. `password_id` names the player password it was made
    // with; removing that password ends the card.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS player_cards (
        session_id INTEGER PRIMARY KEY NOT NULL REFERENCES portal_sessions(id) ON DELETE CASCADE,
        password_id TEXT REFERENCES player_passwords(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_player_cards_password ON player_cards(password_id)",
    ),
    // The tokens of a player card, by SHA-256: one-hour access tokens and
    // thirty-day refresh tokens. Using a refresh token mints a new pair and
    // gives every other refresh token of the card ten more minutes, so two
    // refreshes racing with the same token both succeed and the losing
    // token stops working soon after.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS player_card_tokens (
        token_hash TEXT PRIMARY KEY NOT NULL,
        session_id INTEGER NOT NULL REFERENCES portal_sessions(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
        expires_at TEXT NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_player_card_tokens_session ON player_card_tokens(session_id, kind)",
    ),
    // Inbound webhooks (docs/adr/storage-destinations.md, decision 6): one
    // row per instance and `[[webhooks]]` name, holding the URL token
    // sealed with the library key and its SHA-256 for the public route's
    // lookup. `missed` is set when a request was dropped (the waiting cap
    // was full or a request expired unacknowledged) and cleared by the next
    // pull, which reports it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_webhooks (
        instance_id TEXT NOT NULL,
        name TEXT NOT NULL,
        token_hash TEXT NOT NULL,
        token_sealed TEXT NOT NULL,
        token_nonce TEXT NOT NULL,
        missed INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        PRIMARY KEY (instance_id, name)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE UNIQUE INDEX IF NOT EXISTS idx_plugin_webhooks_token ON plugin_webhooks(token_hash)",
    ),
    // Stored webhook requests waiting for their plugin. The kept headers
    // (as JSON) followed by the body live in `plugin_webhook_chunks` rows
    // sized from the database plugin's limits,
    // and this row is written in the same batch as the last chunk, so a
    // delivery is visible only once its body is complete. `visible_at_ms`
    // is when the next pull may lease the row (0 when never leased);
    // `lease_id` names the current lease, empty before the first pull.
    // `trace_parent` is the receiving request's W3C `traceparent`, so the
    // pull that hands the request to the guest names that trace.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_webhook_deliveries (
        delivery_id TEXT PRIMARY KEY NOT NULL,
        instance_id TEXT NOT NULL,
        name TEXT NOT NULL,
        received_at_ms INTEGER NOT NULL,
        expires_at_ms INTEGER NOT NULL,
        visible_at_ms INTEGER NOT NULL DEFAULT 0,
        attempt INTEGER NOT NULL DEFAULT 0,
        lease_id TEXT NOT NULL DEFAULT '',
        headers_bytes INTEGER NOT NULL,
        body_bytes INTEGER NOT NULL,
        chunk_bytes INTEGER NOT NULL,
        trace_parent TEXT NOT NULL DEFAULT ''
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_webhook_deliveries_queue
        ON plugin_webhook_deliveries(instance_id, name, received_at_ms)",
    ),
    // Body chunks of stored webhook requests. They carry the owner and the
    // expiry of their delivery so a chunk set an unfinished write left
    // behind is pruned with the expired deliveries.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_webhook_chunks (
        delivery_id TEXT NOT NULL,
        seq INTEGER NOT NULL,
        instance_id TEXT NOT NULL,
        name TEXT NOT NULL,
        expires_at_ms INTEGER NOT NULL,
        data BLOB NOT NULL,
        PRIMARY KEY (delivery_id, seq)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_webhook_chunks_expiry
        ON plugin_webhook_chunks(instance_id, name, expires_at_ms)",
    ),
    // One row per item seen in a drop folder (`control_plane::intake_items`):
    // a storage instance with the intake role. `item_hash` is the SHA-256 of
    // `item_key` (the item's top-level path, at most 1,024 bytes), so the
    // key stays short however long the name is. `signature` is the item's
    // `bookclerk_intake::ItemSignature`; an item is ingested once it has
    // stayed the same since `quiet_since_ms` for the folder's quiet period.
    // A `cleanup` row's ingest has ended and moving or deleting its files
    // has not: `cleanup` holds the plan (the outcome, where the files go,
    // and when to try again) as JSON, and `signature` the files left.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS intake_items (
        plugin_instance_id TEXT NOT NULL,
        item_hash TEXT NOT NULL,
        item_key TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('settling', 'queued', 'done', 'failed', 'cleanup')),
        signature TEXT NOT NULL,
        quiet_since_ms INTEGER NOT NULL,
        batch_id TEXT,
        error TEXT,
        cleanup TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_instance_id, item_hash),
        FOREIGN KEY (plugin_instance_id) REFERENCES plugin_instances(plugin_instance_id) ON DELETE CASCADE
    )",
    ),
    // Metadata gap-fill attempts that left an edition's gaps open
    // (`store::edition_enrichment`): a record that filled only some gaps
    // (`partial`) or no record that matched (`unmatched`). Gap-filling
    // skips the edition until `attempted_at` is old enough, so titles that
    // never match do not spend every run's request budget, and a partial
    // fill is asked again later for the rest. One row per edition and
    // enricher; a newer attempt replaces it.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_enrich_attempts (
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        enricher TEXT NOT NULL,
        outcome TEXT NOT NULL CHECK (outcome IN ('partial', 'unmatched')),
        attempted_at TEXT NOT NULL,
        PRIMARY KEY (edition_id, enricher)
    )",
    ),
    // A slot is reserved before a catalog request. Ambiguous replies or a
    // retried child job cannot spend the slot a second time.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS discover_call_slots (
        fetch_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
        store_id TEXT NOT NULL,
        slot INTEGER NOT NULL,
        request_key TEXT NOT NULL,
        PRIMARY KEY (fetch_id, store_id, slot),
        UNIQUE (fetch_id, store_id, request_key)
    )",
    ),
    // One patron's own review of a work: a title and its text, and whether
    // the store personal-state sync may post it on the store account the
    // patron is linked to (docs/adr/store-personal-state.md). Off until
    // the patron ticks it; NULL (also off) while they never chose for this
    // work, so the row says nothing about it to their other libraries
    // (docs/adr/person-state.md). `changed_at` is when the text was last written,
    // or the store's own change time for a review the sync pulled.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS user_reviews (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        title TEXT,
        body TEXT NOT NULL,
        post_to_store INTEGER,
        updated_at TEXT NOT NULL,
        changed_at TEXT,
        PRIMARY KEY (user_id, work_id)
    )",
    ),
    // A book page lists every patron's review of its work.
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_user_reviews_work ON user_reviews(work_id)",
    ),
    // Store personal-state sync of one store account: whether it runs,
    // the patron it last synced for (a new patron starts over), the store's
    // opaque sync token, and when the last pull and push ran.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_personal_sync (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1,
        user_id INTEGER,
        sync_token TEXT,
        pulled_at TEXT,
        pushed_at TEXT,
        last_error TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id),
        FOREIGN KEY (plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // What Bookclerk and the store last agreed on for one title of one
    // store account (JSON, one value per field): the base of the
    // three-way merge that decides whether a side changed since.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_personal_baseline (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        product_id TEXT NOT NULL,
        state TEXT NOT NULL,
        synced_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, product_id),
        FOREIGN KEY (plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // The entries of a store account's want-to-read list, by the store's own
    // reference, each tied to its patron's wish (`title_requests.uuid`, not
    // enforced: an entry outlives its wish). An entry here that the list or
    // the wishlist lost since is a removal to carry to the other side;
    // `listed` is 0 for a wish the store did not take.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS store_wanted_titles (
        plugin_key TEXT NOT NULL,
        account_id TEXT NOT NULL,
        store_ref TEXT NOT NULL,
        wish_uuid TEXT,
        listed INTEGER NOT NULL DEFAULT 1 CHECK (listed IN (0, 1)),
        seen_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, account_id, store_ref),
        FOREIGN KEY (plugin_key, account_id) REFERENCES accounts(plugin_key, account_id) ON DELETE CASCADE
    )",
    ),
    // A plugin's outside accounts (a Discord user, say) and the patron each
    // was linked to, by that patron, over a one-time address
    // (docs/adr/plugin-activity-bindings.md). `label` is how the plugin
    // named the account when it asked.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_patron_links (
        plugin_key TEXT NOT NULL,
        external_id TEXT NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        label TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (plugin_key, external_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_patron_links_user ON plugin_patron_links(user_id)",
    ),
    // The one-time address a plugin was last given for an outside account:
    // the SHA-256 of its token, never the token. Asking again replaces it,
    // confirming it removes it, and expired rows go when the next one is
    // made. `expires_at_ms` is in Unix milliseconds.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_patron_link_requests (
        plugin_key TEXT NOT NULL,
        external_id TEXT NOT NULL,
        token_hash TEXT NOT NULL,
        label TEXT NOT NULL,
        expires_at_ms INTEGER NOT NULL,
        PRIMARY KEY (plugin_key, external_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE UNIQUE INDEX IF NOT EXISTS idx_plugin_patron_link_requests_token
        ON plugin_patron_link_requests(token_hash)",
    ),
    // The codes made in the web app that a plugin can still use up: a
    // patron's, which links the account it is typed from, or, with no
    // `user_id`, the library's. Only the SHA-256 of a code is kept. Using one
    // removes it, a new one replaces the one before, and expired rows go when
    // the next one is made. Times are in Unix milliseconds.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_link_codes (
        code_hash TEXT PRIMARY KEY,
        plugin_key TEXT NOT NULL,
        user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
        made_at_ms INTEGER NOT NULL,
        expires_at_ms INTEGER NOT NULL
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_link_codes_user ON plugin_link_codes(user_id)",
    ),
    // When a patron last took a review back, for as long as they have not
    // written another: a plugin's older change must not bring it back.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS removed_reviews (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
        removed_at TEXT NOT NULL,
        PRIMARY KEY (user_id, work_id)
    )",
    ),
    // What plugins changed for each patron through the `ACTIVITY` binding,
    // for the patron to see: one row per plugin, kind of change and subject
    // (a work, series or person id), with how often and when it last
    // changed. `title` is the subject's name at that time.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS plugin_patron_changes (
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        plugin_key TEXT NOT NULL,
        action TEXT NOT NULL,
        subject_id TEXT NOT NULL,
        title TEXT NOT NULL,
        changes INTEGER NOT NULL DEFAULT 1,
        changed_at TEXT NOT NULL,
        PRIMARY KEY (user_id, plugin_key, action, subject_id)
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_plugin_patron_changes_recent
        ON plugin_patron_changes(user_id, changed_at)",
    ),
    // The acoustic fingerprint of a stored audio file's stream
    // (`docs/adr/audio-fingerprints.md`): `algorithm` names how it was made
    // (`chromaprint-1`), `hashes` counts its 32-bit hashes, `duration_ms` is
    // the audio they cover and `digest` the lowercase hex SHA-256 that names
    // the print. `written_at` is the file row's when the audio was read: the
    // print describes the file only while the two match. `status` is `ok`
    // for a print, whose hashes are the row's `segments` segment rows, and
    // `unreadable` for audio the media worker could not decode (no hashes,
    // an empty digest), kept so the walk does not decode the file again.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_file_fingerprints (
        destination TEXT NOT NULL,
        storage_key TEXT NOT NULL,
        stream_index INTEGER NOT NULL CHECK (stream_index >= 0 AND stream_index < 32),
        written_at TEXT NOT NULL,
        algorithm TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('ok', 'unreadable')),
        hashes INTEGER NOT NULL CHECK (hashes >= 0),
        segments INTEGER NOT NULL CHECK (segments >= 0),
        duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
        digest TEXT NOT NULL,
        computed_at TEXT NOT NULL,
        PRIMARY KEY (destination, storage_key, stream_index),
        FOREIGN KEY(destination, storage_key) REFERENCES edition_files(destination, storage_key) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_file_fingerprints_digest
        ON edition_file_fingerprints(digest)",
    ),
    // A print's hashes, in segments of at most 2,048 (`seq` from 0), each
    // in Chromaprint's compressed encoding (`bookclerk_fingerprint::segment`,
    // under 25 KiB). Segments are written before their print's row, so rows
    // here without one are an unfinished write the next one replaces.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_file_fingerprint_segments (
        destination TEXT NOT NULL,
        storage_key TEXT NOT NULL,
        stream_index INTEGER NOT NULL CHECK (stream_index >= 0 AND stream_index < 32),
        seq INTEGER NOT NULL CHECK (seq >= 0),
        data BLOB NOT NULL,
        PRIMARY KEY (destination, storage_key, stream_index, seq),
        FOREIGN KEY(destination, storage_key) REFERENCES edition_files(destination, storage_key) ON DELETE CASCADE
    )",
    ),
    // Frozen themes (`store::themes`, `docs/plugins/themes.md`), named by the
    // SHA-256 of `document_json`. The one in use is named by the
    // `core.theme` library document; the others wait out their retention,
    // counted from `last_used_at`.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS theme_revisions (
        revision TEXT PRIMARY KEY,
        plugin_key TEXT NOT NULL,
        plugin_version TEXT NOT NULL,
        document_json TEXT NOT NULL,
        last_used_at TEXT NOT NULL
    )",
    ),
    // Their logo files, at most 32 KiB each.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS theme_logos (
        revision TEXT NOT NULL,
        slot TEXT NOT NULL CHECK (slot IN ('light', 'dark')),
        png BLOB NOT NULL,
        PRIMARY KEY (revision, slot),
        FOREIGN KEY(revision) REFERENCES theme_revisions(revision) ON DELETE CASCADE
    )",
    ),
    // Sign-in attempts that missed, per account and step
    // (`store::sign_in_throttle`, `docs/server/sign-in.md`), shared by every
    // host of the library. `account` is `user:<id>`, or a numbered slot for
    // a name nobody has or an integration's account. `client` is empty for
    // the count all unknown clients share, else the keyed hash of a client
    // the account knows. `failures` counts since the last lockout ended and
    // `lockouts` how many ended before; `run` changes whenever `failures`
    // starts over, `revision` with every write.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS sign_in_counts (
        account TEXT NOT NULL,
        step TEXT NOT NULL,
        client TEXT NOT NULL,
        run TEXT NOT NULL,
        revision TEXT NOT NULL,
        failures INTEGER NOT NULL CHECK (failures >= 0),
        lockouts INTEGER NOT NULL CHECK (lockouts >= 0),
        last_attempt_ms INTEGER NOT NULL,
        locked_until_ms INTEGER,
        PRIMARY KEY (account, step, client)
    )",
    ),
    // Clients that completed a sign-in to an account, as keyed hashes.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS sign_in_clients (
        account TEXT NOT NULL,
        client TEXT NOT NULL,
        last_used_ms INTEGER NOT NULL,
        PRIMARY KEY (account, client)
    )",
    ),
    // The time step of the last authenticator code each user used, so no
    // host takes that code or an earlier one again.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS sign_in_code_steps (
        user_id INTEGER PRIMARY KEY NOT NULL,
        last_step INTEGER NOT NULL,
        FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
    )",
    ),
    // What the `transcribe` job made of one stored audio file
    // (`docs/adr/transcripts.md`). A transcript is made of one copy of an
    // edition at a time: every audio file of the copy gets a row here, and
    // the files that held speech get a transcript file beside them, whose
    // key on the same destination is `transcript_key` (empty for a file
    // with no speech in what was listened to, and for an unreadable one).
    // `edition_id` is the edition the audio belongs to, repeated here so a
    // reader finds an edition's rows without a join. `mode` is `sample`
    // (windows spread over the copy) or `full`; `status` is `ok`, or
    // `unreadable` for audio the media worker could not decode, kept so the
    // walk does not read the copy again. `model` is the full name of the
    // speech model (`@<plugin>/<model>`) and `revision` its revision when
    // it wrote the text. `offset_ms` is where the file starts in the
    // copy's running time, `duration_ms` the file's length, `covered_ms`
    // how much of it was listened to and `words` the words written.
    // `written_at` is the audio file row's when it was read. The rows of
    // one copy are written under one `write_id` with `complete` 0 and set
    // to 1 together by the last statement, so an edition counts as
    // transcribed only when every file of the copy has its row.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_file_transcripts (
        destination TEXT NOT NULL,
        storage_key TEXT NOT NULL,
        edition_id TEXT NOT NULL,
        written_at TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('sample', 'full')),
        status TEXT NOT NULL CHECK (status IN ('ok', 'unreadable')),
        model TEXT NOT NULL,
        revision TEXT NOT NULL,
        transcript_key TEXT NOT NULL,
        offset_ms INTEGER NOT NULL CHECK (offset_ms >= 0),
        duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
        covered_ms INTEGER NOT NULL CHECK (covered_ms >= 0),
        words INTEGER NOT NULL CHECK (words >= 0),
        write_id TEXT NOT NULL,
        complete INTEGER NOT NULL DEFAULT 0 CHECK (complete IN (0, 1)),
        computed_at TEXT NOT NULL,
        PRIMARY KEY (destination, storage_key),
        FOREIGN KEY(destination, storage_key) REFERENCES edition_files(destination, storage_key) ON DELETE CASCADE
    )",
    ),
    MigrationOp::Schema(
        r"CREATE INDEX IF NOT EXISTS idx_edition_file_transcripts_edition
        ON edition_file_transcripts(edition_id, complete)",
    ),
    // An edition someone asked a full transcript of: the walk listens to
    // the whole of one copy of it instead of a sample. The row stays, so
    // a copy acquired later is transcribed in full too.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_transcript_requests (
        edition_id TEXT PRIMARY KEY NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        requested_at TEXT NOT NULL
    )",
    ),
    // The words of an edition's transcript and how often each is said, for
    // the search index every node keeps: the transcript files are only on
    // the destination that holds the audio. `write_id` is the transcript's
    // (`edition_file_transcripts.write_id`), and rows whose write is gone
    // count for nothing. `data` is one segment of the words, in byte order
    // over `seq` from 0 (`bookclerk_transcript::words`, at most 24 KiB).
    // Segment 0 is written last, so words with one are whole.
    MigrationOp::Schema(
        r"CREATE TABLE IF NOT EXISTS edition_transcript_words (
        edition_id TEXT NOT NULL REFERENCES editions(id) ON DELETE CASCADE,
        write_id TEXT NOT NULL,
        seq INTEGER NOT NULL CHECK (seq >= 0),
        data BLOB NOT NULL,
        PRIMARY KEY (edition_id, write_id, seq)
    )",
    ),
];
