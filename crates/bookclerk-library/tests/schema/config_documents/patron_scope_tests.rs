use super::*;

fn rule(field: ScopeField, value: &str, effect: RuleEffect) -> ScopeRule {
    ScopeRule {
        field,
        value: value.into(),
        effect,
    }
}

#[test]
fn an_empty_document_restricts_nothing() {
    let scope: PatronScope = serde_json::from_str("{}").unwrap();
    assert_eq!(scope, PatronScope::unrestricted());
    assert!(scope.sees_everything());
    assert!(serde_json::from_str::<PatronScope>(r#"{"other":1}"#).is_err());
}

#[test]
fn validation_bounds_rules() {
    let mut scope = PatronScope {
        rules: vec![
            rule(ScopeField::Genre, " Kids ", RuleEffect::Include),
            rule(ScopeField::Genre, "kids", RuleEffect::Exclude),
        ],
        explicit: Default::default(),
    };
    scope.validate().unwrap();
    scope
        .rules
        .push(rule(ScopeField::Genre, "KIDS", RuleEffect::Include));
    assert!(scope.validate().is_err(), "duplicate without case");
    scope.rules.truncate(2);
    // Two labels of one concept, as a scope saved before genres were
    // concepts may hold, still load.
    scope
        .rules
        .push(rule(ScopeField::Genre, "Children", RuleEffect::Include));
    scope.validate().unwrap();
    scope.rules.truncate(2);
    scope
        .rules
        .push(rule(ScopeField::Series, "  ", RuleEffect::Include));
    assert!(scope.validate().is_err(), "blank value");
    scope.rules.truncate(2);
    scope.rules.push(rule(
        ScopeField::Author,
        &"x".repeat(MAX_SCOPE_VALUE_BYTES + 1),
        RuleEffect::Include,
    ));
    assert!(scope.validate().is_err(), "long value");
    let many = PatronScope {
        rules: (0..=MAX_SCOPE_RULES)
            .map(|n| rule(ScopeField::Author, &format!("a{n}"), RuleEffect::Include))
            .collect(),
        explicit: ExplicitContent::Allow,
    };
    assert!(many.validate().is_err(), "too many rules");
    assert_eq!(
        scope.clone().normalized().rules[0].value,
        "Kids",
        "values are trimmed"
    );
}

/// A scope of the most rules, as long as the JSON limit allows.
fn largest_scope() -> PatronScope {
    PatronScope {
        rules: (0..MAX_SCOPE_RULES)
            .map(|n| rule(ScopeField::Genre, &format!("g{n:02}"), RuleEffect::Include))
            .collect(),
        explicit: ExplicitContent::Allow,
    }
}

#[test]
fn validation_bounds_the_written_size() {
    let largest = largest_scope();
    largest.validate().unwrap();
    assert!(serde_json::to_vec(&largest).unwrap().len() <= MAX_SCOPE_JSON_BYTES);
    let longest = PatronScope {
        rules: (0..MAX_SCOPE_RULES)
            .map(|n| {
                rule(
                    ScopeField::Genre,
                    &format!("{n:03}{}", "x".repeat(MAX_SCOPE_VALUE_BYTES - 3)),
                    RuleEffect::Include,
                )
            })
            .collect(),
        explicit: ExplicitContent::Allow,
    };
    assert!(longest.validate().is_err(), "the most values of 256 bytes");
    assert!(
        usize::try_from(bookclerk_plugin_abi::db_execute::HOST_MIN_CELL_BYTES)
            .is_ok_and(|cell| MAX_SCOPE_JSON_BYTES <= cell),
        "a stored scope fits the smallest cell a database plugin may return"
    );
}

/// A scope of the most rules whose compact JSON is exactly `bytes` long.
fn scope_of_json_length(bytes: usize) -> PatronScope {
    let mut scope = largest_scope();
    let short = serde_json::to_vec(&scope).unwrap().len();
    let last = scope.rules.last_mut().unwrap();
    last.value.push_str(&"x".repeat(bytes - short));
    assert_eq!(serde_json::to_vec(&scope).unwrap().len(), bytes);
    scope
}

#[tokio::test]
async fn a_scope_write_from_a_stale_read_is_refused_under_every_profile() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let sam = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap();
        let admin = store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let actor = verify_patron_administrator(store, admin.id).await.unwrap();
        let kids = PatronScope {
            rules: vec![rule(ScopeField::Genre, "Kids", RuleEffect::Include)],
            ..PatronScope::default()
        };
        let scary = PatronScope {
            rules: vec![rule(ScopeField::Tag, "Scary", RuleEffect::Exclude)],
            ..PatronScope::default()
        };

        // Two Administrators read Sam following the default; the first
        // write lands, the second is refused instead of replacing it.
        let read = assigned_patron_scope(store, sam.id).await.unwrap();
        assert!(!read.own, "{name}");
        let first = replace_patron_scope(store, sam.id, Some(kids.clone()), &read.version)
            .await
            .unwrap();
        assert!(first.own, "{name}");
        assert_ne!(first.version, read.version, "{name}");
        let err = replace_patron_scope(store, sam.id, Some(scary.clone()), &read.version)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Conflict(_)), "{name}: {err:?}");
        assert_eq!(
            assigned_patron_scope(store, sam.id).await.unwrap().scope,
            kids,
            "{name}"
        );
        // From the fresh version the update, then the return to the
        // default, go through; a stale return is refused too.
        let second = replace_patron_scope(store, sam.id, Some(scary.clone()), &first.version)
            .await
            .unwrap();
        assert_eq!(second.scope, scary, "{name}");
        let err = replace_patron_scope(store, sam.id, None, &first.version)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Conflict(_)), "{name}: {err:?}");
        let back = replace_patron_scope(store, sam.id, None, &second.version)
            .await
            .unwrap();
        assert!(!back.own, "{name}");
        // Equal content, equal version: changed and changed back, the
        // first reading still writes.
        assert_eq!(back.version, read.version, "{name}");
        // The patron's version does not follow the default.
        set_default_patron_scope(store, &actor, kids.clone())
            .await
            .unwrap();
        let now = assigned_patron_scope(store, sam.id).await.unwrap();
        assert_eq!(now.version, read.version, "{name}");
        assert_eq!(now.scope, kids, "{name}");

        // The library's default the same way.
        let default = load_default_patron_scope(store).await.unwrap().unwrap();
        let version = ScopeVersion::of_default(&default.body).unwrap();
        let next = replace_default_patron_scope(store, &actor, scary.clone(), &version)
            .await
            .unwrap();
        assert_eq!(next.body, scary, "{name}");
        let err = replace_default_patron_scope(store, &actor, kids.clone(), &version)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::Conflict(_)), "{name}: {err:?}");
        assert_eq!(default_patron_scope(store).await.unwrap(), scary, "{name}");
        // A library with no stored default has the unrestricted one's
        // version.
        let fresh_kit = sqlite::memory(profile).await;
        let fresh = fresh_kit.store();
        let fresh_admin = fresh
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let fresh_actor = verify_patron_administrator(fresh, fresh_admin.id)
            .await
            .unwrap();
        let unrestricted = ScopeVersion::of_default(&PatronScope::unrestricted()).unwrap();
        replace_default_patron_scope(fresh, &fresh_actor, kids.clone(), &unrestricted)
            .await
            .unwrap();
        assert_eq!(default_patron_scope(fresh).await.unwrap(), kids, "{name}");

        let err = replace_patron_scope(store, 987_654, None, &read.version)
            .await
            .unwrap_err();
        assert!(matches!(err, LibraryError::NotFound(_)), "{name}: {err:?}");
    }
}

#[tokio::test]
async fn a_scope_at_the_json_limit_round_trips() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let sam = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap();
        let admin = store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let actor = verify_patron_administrator(store, admin.id).await.unwrap();
        let at_limit = scope_of_json_length(MAX_SCOPE_JSON_BYTES);
        set_default_patron_scope(store, &actor, at_limit.clone())
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(
            default_patron_scope(store).await.unwrap(),
            at_limit,
            "{name}"
        );
        set_patron_scope(store, sam.id, Some(at_limit.clone()))
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(
            assigned_patron_scope(store, sam.id).await.unwrap().scope,
            at_limit,
            "{name}"
        );
        let over = scope_of_json_length(MAX_SCOPE_JSON_BYTES + 1);
        assert!(
            set_default_patron_scope(store, &actor, over.clone())
                .await
                .is_err(),
            "{name}"
        );
        assert!(
            set_patron_scope(store, sam.id, Some(over)).await.is_err(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn scope_writes_reload_open_library_and_discover_pages() {
    use crate::store_support::{live_revisions, LiveRevisions, LiveTopic};
    use crate::test_support::{sqlite, Profile};
    let moved = |before: &LiveRevisions, after: &LiveRevisions| {
        [LiveTopic::Library, LiveTopic::Discover].map(|topic| {
            let of = |revisions: &LiveRevisions| {
                revisions
                    .iter()
                    .find(|(name, _)| *name == topic)
                    .map(|(_, revision)| revision.0)
                    .unwrap()
            };
            of(after) > of(before)
        })
    };
    let kit = sqlite::memory(Profile::FirstParty).await;
    let store = kit.store();
    let sam = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap();
    let admin = store
        .create_user(UserRole::Administrator, Some("Ada"), None)
        .await
        .unwrap();
    let actor = verify_patron_administrator(store, admin.id).await.unwrap();
    let kids = PatronScope {
        rules: vec![rule(ScopeField::Genre, "Kids", RuleEffect::Include)],
        explicit: Default::default(),
    };
    let before = live_revisions(store).await.unwrap();
    set_patron_scope(store, sam.id, Some(kids.clone()))
        .await
        .unwrap();
    let after_own = live_revisions(store).await.unwrap();
    assert_eq!(
        moved(&before, &after_own),
        [true; 2],
        "a patron's own scope"
    );
    set_default_patron_scope(store, &actor, kids).await.unwrap();
    let after_default = live_revisions(store).await.unwrap();
    assert_eq!(moved(&after_own, &after_default), [true; 2], "the default");
    // A role decides whether a scope applies at all.
    store
        .set_user_role(sam.id, UserRole::Administrator)
        .await
        .unwrap();
    let after_role = live_revisions(store).await.unwrap();
    assert!(moved(&after_default, &after_role)[1], "a role");
}

#[tokio::test]
async fn the_largest_default_scope_is_stored() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let admin = store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let actor = verify_patron_administrator(store, admin.id).await.unwrap();
        set_default_patron_scope(store, &actor, largest_scope())
            .await
            .unwrap_or_else(|err| panic!("{}: {err}", profile.name()));
        assert_eq!(
            default_patron_scope(store).await.unwrap(),
            largest_scope(),
            "{}",
            profile.name()
        );
    }
}

#[tokio::test]
async fn members_follow_the_default_until_given_their_own() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let sam = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap();
        let admin = store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();

        let assigned = assigned_patron_scope(store, sam.id).await.unwrap();
        assert_eq!(assigned.scope, PatronScope::unrestricted(), "{name}");
        assert!(!assigned.own, "{name}");
        assert_eq!(work_scope_for_user(store, &sam).await.unwrap(), None);

        // An Administrator writes the default; a Member may not.
        let actor = verify_patron_administrator(store, admin.id).await.unwrap();
        assert!(verify_patron_administrator(store, sam.id).await.is_err());
        let kids = PatronScope {
            rules: vec![rule(ScopeField::Genre, " Kids ", RuleEffect::Include)],
            explicit: Default::default(),
        };
        set_default_patron_scope(store, &actor, kids.clone())
            .await
            .unwrap();
        let expected = kids.clone().normalized();
        assert_eq!(default_patron_scope(store).await.unwrap(), expected);
        assert_eq!(
            scope_for_user(store, &sam).await.unwrap(),
            Some(expected.clone()),
            "{name}: a Member follows the default"
        );
        assert_eq!(scope_for_user(store, &admin).await.unwrap(), None);
        assert_eq!(
            work_scope_for_user(store, &sam).await.unwrap(),
            Some(WorkScope {
                include: vec![
                    (WorkFacet::Genre, "children".into()),
                    (WorkFacet::GenreLabel, "kids".into()),
                ],
                exclude: Vec::new(),
                owner: Some(sam.id),
            }),
            "{name}"
        );
        assert_eq!(
            default_work_scope(store).await.unwrap(),
            Some(WorkScope {
                include: vec![
                    (WorkFacet::Genre, "children".into()),
                    (WorkFacet::GenreLabel, "kids".into()),
                ],
                ..WorkScope::default()
            }),
            "{name}: the default for a caller with no user"
        );

        // Their own scope, replaced, then removed.
        let own = PatronScope {
            rules: vec![rule(ScopeField::Series, "Discworld", RuleEffect::Exclude)],
            explicit: Default::default(),
        };
        let set = set_patron_scope(store, sam.id, Some(own.clone()))
            .await
            .unwrap();
        assert!(set.own, "{name}");
        assert_eq!(set.scope, own, "{name}");
        let set = set_patron_scope(store, sam.id, Some(kids.clone()))
            .await
            .unwrap();
        assert_eq!(set.scope, expected, "{name}: replaced");
        let back = set_patron_scope(store, sam.id, None).await.unwrap();
        assert!(!back.own, "{name}");
        assert_eq!(back.scope, expected, "{name}: the default again");

        // Bad input and unknown users are refused.
        let blank = PatronScope {
            rules: vec![rule(ScopeField::Author, " ", RuleEffect::Include)],
            explicit: Default::default(),
        };
        assert!(set_patron_scope(store, sam.id, Some(blank)).await.is_err());
        assert!(set_patron_scope(store, 9999, None).await.is_err());
        assert!(assigned_patron_scope(store, 9999).await.is_err());

        // The patron's linked accounts ride along as their own books.
        store
            .upsert_account("audible", "acct-1", "us", None, true, "audible")
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(sam.id, None)
            .await
            .unwrap();
        store
            .link_account(identity.id, "audible", "acct-1", "audible")
            .await
            .unwrap();
        assert_eq!(
            work_scope_for_user(store, &sam)
                .await
                .unwrap()
                .map(|scope| scope.owner),
            Some(Some(sam.id)),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_discover_subject_gets_the_scope_of_whoever_it_is() {
    use crate::test_support::{sqlite, Profile};
    use crate::DiscoverSubject;
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let sam = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap();
        let admin = store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let actor = verify_patron_administrator(store, admin.id).await.unwrap();
        set_default_patron_scope(
            store,
            &actor,
            PatronScope {
                rules: vec![rule(ScopeField::Genre, "Kids", RuleEffect::Include)],
                explicit: Default::default(),
            },
        )
        .await
        .unwrap();
        set_patron_scope(
            store,
            sam.id,
            Some(PatronScope {
                rules: vec![rule(ScopeField::Series, "Discworld", RuleEffect::Exclude)],
                explicit: Default::default(),
            }),
        )
        .await
        .unwrap();
        let of = |subject: DiscoverSubject| async move {
            work_scope_for_subject(store, &subject).await.unwrap()
        };
        let sams = work_scope_for_user(store, &sam).await.unwrap();
        assert!(sams.is_some(), "{name}");
        assert_eq!(of(DiscoverSubject::Operator).await, None, "{name}");
        assert_eq!(of(DiscoverSubject::User(admin.id)).await, None, "{name}");
        assert_eq!(of(DiscoverSubject::User(sam.id)).await, sams, "{name}");
        let default = default_work_scope(store).await.unwrap();
        assert!(default.is_some(), "{name}");
        assert_eq!(
            of(DiscoverSubject::User(9999)).await,
            default,
            "{name}: a user since removed gets the default"
        );
        assert_eq!(
            of(DiscoverSubject::Portal(9999)).await,
            default,
            "{name}: an identity linked to nobody gets the default"
        );
        let identity = store
            .ensure_local_portal_identity(sam.id, None)
            .await
            .unwrap();
        assert_eq!(
            of(DiscoverSubject::Portal(identity.id)).await,
            sams,
            "{name}: a linked identity gets its user's scope"
        );
    }
}

/// A well-formed version token for request bodies.
const VERSION: &str = "0123456789abcdef0123456789abcdef";

/// Reads `scope` as the scope of a default-scope body, the way the
/// route reads it.
fn parse_default_scope(scope: &[u8]) -> Result<PatronScope> {
    let mut body = br#"{"expected_version":""#.to_vec();
    body.extend_from_slice(VERSION.as_bytes());
    body.extend_from_slice(br#"","scope":"#);
    body.extend_from_slice(scope);
    body.push(b'}');
    parse_default_scope_request(&body).map(|body| body.scope)
}

#[test]
fn scopes_read_only_from_the_documented_shape() {
    assert!(parse_default_scope(b"{}").unwrap().rules.is_empty());
    let rule = br#"{"rules":[{"field":"genre","value":" Kids ","effect":"include"}]}"#;
    assert_eq!(parse_default_scope(rule).unwrap().rules[0].value, "Kids");
    for refused in [
        &b"[]"[..],
        br#"[[]]"#,
        br#"null"#,
        br#"{"rules":[["genre","Kids","include"]]}"#,
        br#"{"rules":[{"field":{"genre":null},"value":"Kids","effect":"include"}]}"#,
        br#"{"rules":null}"#,
        br#"{"rules":[],"rules":[]}"#,
        br#"{"rules":[{"field":"genre","value":"Kids"}]}"#,
        br#"{"rules":[{"field":"genre","field":"genre","value":"Kids","effect":"include"}]}"#,
        br#"{"explicit":"maybe"}"#,
        br#"{"explicit":true}"#,
        br#"{"explicit":"hide","explicit":"hide"}"#,
    ] {
        assert!(
            matches!(parse_default_scope(refused), Err(LibraryError::Invalid(_))),
            "{}",
            String::from_utf8_lossy(refused)
        );
    }
    let user = |body: &str| parse_user_scope_request(body.as_bytes());
    let version = ScopeVersion::parse(VERSION).unwrap();
    let read = user(&format!(r#"{{"expected_version":"{VERSION}"}}"#)).unwrap();
    assert_eq!((read.scope, read.expected_version), (None, version.clone()));
    let read = user(&format!(
        r#"{{"scope":null,"expected_version":"{VERSION}"}}"#
    ))
    .unwrap();
    assert_eq!(read.scope, None);
    for refused in [
        "[null]".to_owned(),
        "{}".to_owned(),
        r#"{"scope":null}"#.to_owned(),
        r#"{"scope":null,"expected_version":null}"#.to_owned(),
        r#"{"scope":null,"expected_version":"ABCDEF0123456789ABCDEF0123456789"}"#.to_owned(),
        r#"{"scope":null,"expected_version":"0123"}"#.to_owned(),
        format!(r#"{{"scope":null,"scope":null,"expected_version":"{VERSION}"}}"#),
        format!(
            r#"{{"expected_version":"{VERSION}","expected_version":"{VERSION}","scope":null}}"#
        ),
    ] {
        assert!(
            matches!(user(&refused), Err(LibraryError::Invalid(_))),
            "{refused}"
        );
    }
    for refused in [
        "{}".to_owned(),
        format!(r#"{{"expected_version":"{VERSION}"}}"#),
        r#"{"scope":{}}"#.to_owned(),
    ] {
        assert!(
            matches!(
                parse_default_scope_request(refused.as_bytes()),
                Err(LibraryError::Invalid(_))
            ),
            "{refused}"
        );
    }
    // What the reader takes, the writer gives back.
    let scope = parse_default_scope(rule).unwrap();
    let json = serde_json::to_vec(&scope).unwrap();
    assert_eq!(parse_default_scope(&json).unwrap(), scope);
    assert!(
        !json.windows(8).any(|w| w == b"explicit"),
        "allow is left out"
    );
    let hide = parse_default_scope(br#"{"explicit":"hide"}"#).unwrap();
    assert_eq!(hide.explicit, ExplicitContent::Hide);
    let json = serde_json::to_vec(&hide).unwrap();
    assert_eq!(parse_default_scope(&json).unwrap(), hide);
    assert_eq!(
        parse_default_scope(br#"{"explicit":"allow"}"#).unwrap(),
        PatronScope::unrestricted()
    );
}

#[test]
fn a_composite_store_label_rule_keys_what_the_index_stores() {
    let scope = PatronScope {
        rules: vec![rule(
            ScopeField::Genre,
            "Unlisted A > Unlisted B",
            RuleEffect::Exclude,
        )],
        explicit: ExplicitContent::Allow,
    };
    assert_eq!(
        scope.facet_keys(RuleEffect::Exclude),
        [
            (
                WorkFacet::Genre,
                crate::facet_key("Unlisted A > Unlisted B")
            ),
            (
                WorkFacet::GenreLabel,
                crate::facet_key("Unlisted A > Unlisted B")
            ),
            (WorkFacet::GenreLabel, "unlisted b".to_string()),
        ]
    );
}

#[test]
fn hiding_explicit_books_excludes_the_explicit_facet() {
    let hide = PatronScope {
        rules: vec![rule(ScopeField::Genre, "Kids", RuleEffect::Include)],
        explicit: ExplicitContent::Hide,
    };
    assert!(!hide.sees_everything());
    assert_eq!(
        hide.facet_keys(RuleEffect::Exclude),
        [(WorkFacet::Explicit, EXPLICIT_FACET_KEY.to_string())]
    );
    assert_eq!(
        hide.facet_keys(RuleEffect::Include),
        [
            (WorkFacet::Genre, "children".to_string()),
            (WorkFacet::GenreLabel, "kids".to_string()),
        ]
    );
    let only_hide = PatronScope {
        explicit: ExplicitContent::Hide,
        ..PatronScope::default()
    };
    assert!(!only_hide.sees_everything());
}

#[tokio::test]
async fn a_scope_hides_works_a_store_marks_explicit_under_every_profile() {
    use crate::store::library_index::WorkPageQuery;
    use crate::store::{NewBook, ScannedTitle};
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let title = |asin: &str, label: &str, is_explicit: Option<bool>| ScannedTitle {
            is_explicit,
            ..ScannedTitle::from(NewBook::minimal(asin, "acct", "us", label))
        };
        store
            .upsert_scanned_titles(&[
                title("B0ADULT01", "After Dark", Some(true)),
                title("B0CLEAN01", "Gruffalo", Some(false)),
                title("B0UNKNOWN", "Dune", None),
            ])
            .await
            .unwrap();
        let mut ids = Vec::new();
        for asin in ["B0ADULT01", "B0CLEAN01", "B0UNKNOWN"] {
            let held = store.held_title(asin, "acct").await.unwrap().unwrap();
            ids.push(
                store
                    .work_of_holding(&held.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        store.refresh_library_works(&ids).await.unwrap();
        let hide = PatronScope {
            explicit: ExplicitContent::Hide,
            ..PatronScope::default()
        };
        let mut query = WorkPageQuery {
            limit: 10,
            scope: Some(WorkScope {
                include: hide.facet_keys(RuleEffect::Include),
                exclude: hide.facet_keys(RuleEffect::Exclude),
                owner: None,
            }),
            ..WorkPageQuery::default()
        };
        let mut titles = Vec::new();
        loop {
            let page = store.library_works_page(&query).await.unwrap();
            titles.extend(page.works.into_iter().map(|w| w.title));
            match page.next {
                Some(next) => query.after = Some(next),
                None => break,
            }
        }
        titles.sort();
        assert_eq!(titles, ["Dune", "Gruffalo"], "{name}");
    }
}

#[test]
fn only_patrons_are_scoped() {
    assert!(role_is_scoped(UserRole::Member));
    assert!(!role_is_scoped(UserRole::Administrator));
    assert!(!role_is_scoped(UserRole::Owner));
}
