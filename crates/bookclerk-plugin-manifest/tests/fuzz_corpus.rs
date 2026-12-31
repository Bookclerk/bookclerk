//! Replays the checked-in `plugin_manifest`, `egress_policy`,
//! `cron_schedule` and `host_file_target` fuzz corpora in PR CI (no libFuzzer required), with the
//! same oracles as the targets, so an input that once broke a manifest or
//! policy check stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

use bookclerk_plugin_manifest::{
    canonical_ip, consent_domains_for, derive_setting_destination, format_manifest, host_matches,
    is_local_network, normalize_domain_pattern, normalize_hostname, normalize_local_name,
    normalize_tcp_host, parse, split_domain_entry, EgressPolicy, NetworkMode,
    ObservabilitySignalKind, ANY_PUBLIC_HOST, NETWORK_BINDING,
};

/// Regular files directly under `fuzz/corpus/<target>/`, canonicalized and
/// confined to that directory.
// Test helper: a missing corpus is a failed test, not a handled error.
#[allow(clippy::expect_used)]
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus for {target}");
    files
}

/// Spellings of one restricted destination that must all be refused without a
/// CIDR grant (mirrors the target): as given, trailing dot, padded, upper case,
/// and ASCII digits replaced by their fullwidth forms, which IDNA maps back.
fn restricted_spellings(host: &str) -> Vec<String> {
    let fullwidth: String = host
        .chars()
        .map(|c| match c {
            '0'..='9' => char::from_u32(0xff10 + (u32::from(c) - u32::from('0'))).unwrap_or(c),
            other => other,
        })
        .collect();
    vec![
        host.to_string(),
        format!("{host}."),
        format!(" {host}. "),
        host.to_ascii_uppercase(),
        fullwidth,
    ]
}

/// Destinations that must need an explicit CIDR grant (mirrors the target).
const RESTRICTED: &[&str] = &[
    "localhost",
    "LOCALHOST.",
    "a.localhost",
    "\u{ff4c}ocalhost",
    "localhost%41",
    "localhost.localdomain",
    "metadata.google.internal",
    "127.0.0.1",
    "127.1.2.3",
    "127.1",
    "2130706433",
    "0x7f.0.0.1",
    "0177.0.0.1",
    "0x7f000001",
    "::1",
    "[::1]",
    "[::ffff:7f00:1]",
    "0.0.0.0",
    "10.0.0.1",
    "172.16.0.1",
    "192.168.1.1",
    "169.254.169.254",
    "fe80::1",
    "::ffff:127.0.0.1",
];

#[test]
fn fuzz_corpus_plugin_manifest_round_trips() {
    let mut parsed = 0;
    for path in corpus_files("plugin_manifest") {
        let text = std::fs::read_to_string(&path).expect("read");
        let Ok(manifest) = parse(&text) else {
            continue;
        };
        parsed += 1;
        manifest.validate().expect("parse() validated");
        if let Some(table) = &manifest.observability {
            assert!(
                !table.sends(ObservabilitySignalKind::DataPoints) || table.store,
                "data_points outside a store: {}",
                path.display()
            );
            assert!(
                !(table.store && table.sends(ObservabilitySignalKind::Tail)),
                "a store took tail: {}",
                path.display()
            );
        }
        let formatted = format_manifest(&manifest)
            .unwrap_or_else(|err| panic!("format {}: {err}", path.display()));
        assert_eq!(
            parse(&formatted).expect("reparse"),
            manifest,
            "{}",
            path.display()
        );
        let _ = consent_domains_for(&manifest);
        let policy = EgressPolicy::from_manifest(&manifest);
        if manifest.capabilities.network.mode == NetworkMode::Deny {
            assert_eq!(policy.mode, NetworkMode::Deny, "{}", path.display());
        }
        let _ = policy.to_policy_json();
        assert!(
            !manifest
                .binding_names()
                .iter()
                .any(|n| n == NETWORK_BINDING),
            "{}",
            path.display()
        );
        for setting in &manifest.settings {
            if setting.default_port.is_some() {
                assert!(setting.network.is_some(), "{}", path.display());
            }
            let (Some(network), Some(value)) = (
                setting.network,
                setting.default.as_ref().and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            if let Ok(destination) =
                derive_setting_destination(network, setting.default_port, value)
            {
                assert_eq!(destination.network, network);
                assert_ne!(destination.port, 0, "{}", path.display());
            }
        }
    }
    assert!(parsed > 0, "no plugin_manifest seed parsed");
}

/// The consent-scope oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/plugin_scopes.rs"]
mod plugin_scopes_oracle;

#[test]
fn fuzz_corpus_plugin_manifest_asks_for_every_scope() {
    let mut scopes = 0;
    for path in corpus_files("plugin_manifest") {
        let text = std::fs::read_to_string(&path).expect("read");
        if let Ok(manifest) = parse(&text) {
            plugin_scopes_oracle::check(&manifest);
            scopes += manifest.scope_requests().len();
        }
    }
    assert!(scopes > 0, "no plugin_manifest seed asks for a scope");
}

/// The graphics card oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/plugin_gpu.rs"]
mod plugin_gpu_oracle;

#[test]
// Test code: an unreadable corpus file is a failed test.
#[allow(clippy::expect_used)]
fn fuzz_corpus_plugin_manifest_keeps_the_graphics_card_rules() {
    let mut asking = 0;
    for path in corpus_files("plugin_manifest") {
        let text = std::fs::read_to_string(&path).expect("read");
        if let Ok(manifest) = parse(&text) {
            asking += usize::from(plugin_gpu_oracle::check(&text, &manifest));
        }
    }
    assert!(
        asking > 0,
        "no plugin_manifest seed asks for a graphics card"
    );
}

/// The graphics card seeds are accepted or refused for the reason they are
/// named after.
#[test]
// Test code: an unreadable corpus file is a failed test.
#[allow(clippy::expect_used)]
fn fuzz_corpus_plugin_manifest_judges_each_graphics_card_seed() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/plugin_manifest");
    for (name, verdict) in [
        ("native", Ok(())),
        // `"\u0067pu"` is the key `gpu`: the text never says the word.
        ("escaped-key", Ok(())),
        ("workerd", Err("needs runtime = \"native\"")),
        (
            "blank-reason",
            Err("capabilities.gpu.reason must be one line"),
        ),
        ("two-lines", Err("capabilities.gpu.reason must be one line")),
        (
            "long-reason",
            Err("capabilities.gpu.reason must be one line"),
        ),
        ("no-reason", Err("missing field `reason`")),
        ("names-a-device", Err("unknown field `device`")),
    ] {
        let seed = dir.join(format!("gpu-{name}.toml"));
        let text = std::fs::read_to_string(seed).expect("seed");
        match (parse(&text), verdict) {
            (Ok(manifest), Ok(())) => {
                assert!(plugin_gpu_oracle::check(&text, &manifest), "{name}");
            }
            (Err(refused), Err(why)) => {
                assert!(refused.to_string().contains(why), "{name}: {refused}");
            }
            (parsed, _) => panic!("{name}: {parsed:?}"),
        }
    }
}

/// The link code oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/link_codes.rs"]
mod link_codes_oracle;

#[test]
// Test code: an unreadable corpus file is a failed test.
#[allow(clippy::expect_used)]
fn fuzz_corpus_plugin_manifest_bounds_link_codes() {
    let mut kinds = 0;
    for path in corpus_files("plugin_manifest") {
        let text = std::fs::read_to_string(&path).expect("read");
        if let Ok(manifest) = parse(&text) {
            kinds += link_codes_oracle::check(&manifest);
        }
    }
    assert!(kinds > 0, "no plugin_manifest seed takes link codes");
}

/// The link code seeds are accepted or refused for the reason they are named
/// after.
#[test]
// Test code: an unreadable corpus file is a failed test.
#[allow(clippy::expect_used)]
fn fuzz_corpus_plugin_manifest_judges_each_link_code_seed() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/plugin_manifest");
    for (name, verdict) in [
        ("both-kinds", Ok(2)),
        ("longest-words", Ok(1)),
        ("no-kind", Err("needs `[link_codes.patron]`")),
        ("other-queue", Err("must be one of the plugin's")),
        ("no-write", Err("needs `[bindings.patrons]` with `write`")),
        ("two-lines", Err("link_codes.patron.hint must be one line")),
        ("long-name", Err("link_codes.patron.name must be one line")),
        ("unknown-kind", Err("unknown field `guest`")),
    ] {
        let seed = dir.join(format!("link-codes-{name}.toml"));
        let text = std::fs::read_to_string(seed).expect("seed");
        match (parse(&text), verdict) {
            (Ok(manifest), Ok(kinds)) => {
                assert_eq!(link_codes_oracle::check(&manifest), kinds, "{name}");
            }
            (Err(refused), Err(why)) => {
                assert!(refused.to_string().contains(why), "{name}: {refused}");
            }
            (parsed, _) => panic!("{name}: {parsed:?}"),
        }
    }
}

/// The `data_points` and `tail` seeds: only a store may take
/// `data_points`, and a store may not take `tail`.
// Test code: a missing seed is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_plugin_manifest_keeps_data_points_to_stores() {
    let seed = |name: &str| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/plugin_manifest");
        std::fs::read_to_string(dir.join(name)).expect("seed")
    };
    let store =
        parse(&seed("observability-store-data-points.toml")).expect("a store takes data_points");
    let table = store.observability.expect("observability table");
    assert!(table.store);
    assert!(table.sends(ObservabilitySignalKind::DataPoints));
    let refused = parse(&seed("observability-data-points-not-store.toml"))
        .expect_err("only a store takes data_points");
    assert!(
        refused.to_string().contains("only an observability store"),
        "{refused}"
    );
    let consumer =
        parse(&seed("observability-tail-consumer.toml")).expect("a destination takes tail");
    let table = consumer.observability.expect("observability table");
    assert!(!table.store);
    assert!(table.sends(ObservabilitySignalKind::Tail));
    let refused =
        parse(&seed("observability-store-tail.toml")).expect_err("a store does not take tail");
    assert!(
        refused.to_string().contains("does not take `tail`"),
        "{refused}"
    );
}

#[test]
fn fuzz_corpus_egress_policy_holds_invariants() {
    let mut parsed = 0;
    for path in corpus_files("egress_policy") {
        let text = std::fs::read_to_string(&path).expect("read");
        let Ok(policy) = serde_json::from_str::<EgressPolicy>(&text) else {
            continue;
        };
        parsed += 1;
        let json = serde_json::to_string(&policy).expect("serialize");
        assert_eq!(
            serde_json::from_str::<EgressPolicy>(&json).expect("reparse"),
            policy
        );
        if policy.mode == NetworkMode::Deny {
            for host in RESTRICTED
                .iter()
                .copied()
                .chain(policy.domains.iter().map(String::as_str))
            {
                assert!(
                    !policy.allows_initial(host)
                        && !policy.allows_tcp(host, 443)
                        && !policy.allows_redirect(host, 0),
                    "deny mode allowed {host:?} via {}",
                    path.display()
                );
            }
        }
        assert!(
            !policy.allows_redirect("example.com", policy.max_redirects),
            "hop budget exceeded via {}",
            path.display()
        );
        if policy.address_cidrs.is_empty() {
            for host in RESTRICTED
                .iter()
                .flat_map(|host| restricted_spellings(host))
            {
                assert!(
                    !policy.allows_initial(&host),
                    "{host:?} via {}",
                    path.display()
                );
                assert!(
                    !policy.allows_tcp(&host, 443),
                    "{host:?} via {}",
                    path.display()
                );
                assert!(
                    !policy.allows_redirect(&host, 0),
                    "{host:?} via {}",
                    path.display()
                );
                for port in policy.tcp.iter().flat_map(|grant| grant.ports.iter()) {
                    assert!(
                        !policy.allows_tcp(&host, *port),
                        "{host:?}:{port} via {}",
                        path.display()
                    );
                }
            }
        }
        for pattern in policy
            .domains
            .iter()
            .chain(policy.tcp.iter().map(|g| &g.host))
        {
            if let Some(suffix) = pattern.strip_prefix("*.") {
                if let Some(normalized) = normalize_hostname(suffix) {
                    assert_eq!(
                        normalize_hostname(&normalized).as_deref(),
                        Some(normalized.as_str())
                    );
                    assert!(host_matches(suffix, pattern));
                    assert!(host_matches(&format!("a.{normalized}"), pattern));
                    assert!(!host_matches(&format!("x{suffix}"), pattern));
                }
            }
            assert!(!policy.allows_initial(&format!("{pattern}%41")));
        }
        // `*` grants hostnames only, and never a socket.
        if !policy.domains.is_empty() && policy.domains.iter().all(|d| d == ANY_PUBLIC_HOST) {
            for host in ["8.8.8.8", "1.1.1.1", "[2606:4700::1111]", "134744072"] {
                assert!(
                    !policy.allows_initial(host),
                    "`*` allowed {host} via {}",
                    path.display()
                );
            }
        }
        for grant in policy.tcp.iter().filter(|g| g.host == ANY_PUBLIC_HOST) {
            for port in &grant.ports {
                assert!(
                    !policy.allows_tcp("example.com", *port),
                    "`*` TCP grant opened a socket via {}",
                    path.display()
                );
            }
        }
        check_user_agent(&policy);
        check_ports(&policy);
        check_local_names(&policy);
        check_pending_settings(&policy);
    }
    assert!(parsed > 0, "no egress_policy seed parsed");
}

/// Pending setting destinations grant nothing and label only their own host
/// and port (the fuzz target's pending oracle).
fn check_pending_settings(policy: &EgressPolicy) {
    let without = EgressPolicy {
        pending_settings: Vec::new(),
        ..policy.clone()
    };
    for pending in &policy.pending_settings {
        let (host, port) = (pending.host.as_str(), pending.port);
        assert_eq!(
            policy.allows_fetch(host, port),
            without.allows_fetch(host, port)
        );
        assert_eq!(
            policy.allows_tcp(host, port),
            without.allows_tcp(host, port)
        );
        let Some(found) = policy.pending_setting_for(host, port) else {
            panic!("pending entry {host}:{port} does not label its own destination");
        };
        assert_eq!(found.port, port);
        assert!(policy
            .pending_setting_for(host, port.wrapping_add(1))
            .is_none_or(|other| other.port == port.wrapping_add(1)));
    }
}

/// The port an entry names, parsed without the crate's splitter (mirrors the
/// target): `Some(None)` when it names none, `None` when malformed.
fn oracle_entry_port(entry: &str) -> Option<Option<u16>> {
    let text = if entry.starts_with('[') {
        match entry.find("]:") {
            Some(at) => &entry[at + 2..],
            None if entry.ends_with(']') => return Some(None),
            None => return None,
        }
    } else if entry.matches(':').count() == 1 {
        entry.rsplit(':').next().unwrap_or("")
    } else {
        return Some(None);
    };
    let digits_ok = !text.is_empty()
        && !text.starts_with('0')
        && text.len() <= 5
        && text.bytes().all(|b| b.is_ascii_digit());
    if !digits_ok {
        return None;
    }
    let port: u32 = text.parse().ok()?;
    Some(Some(u16::try_from(port).ok()?))
}

/// Whether `entry` grants `port`: its own port, else 80 and 443.
fn oracle_entry_grants(entry: &str, port: u16) -> bool {
    match oracle_entry_port(entry) {
        Some(Some(granted)) => granted == port,
        Some(None) => port == 80 || port == 443,
        None => false,
    }
}

/// Fetch and redirect reach exactly the ports their entry grants, and the
/// isolate tunnel rule is their union with TCP on each port (mirrors the
/// target).
fn check_ports(policy: &EgressPolicy) {
    let mut hosts: Vec<String> = Vec::new();
    for entry in &policy.domains {
        let host = split_domain_entry(entry).map_or(entry.as_str(), |(host, _)| host);
        let bare = host.strip_prefix("*.").unwrap_or(host);
        hosts.push(host.to_string());
        hosts.push(bare.to_string());
        hosts.push(format!("a.{bare}"));
        if bare.contains(':') {
            hosts.push(format!("[{bare}]"));
        }
    }
    let mut ports = vec![1_u16, 80, 443, 8443, 65535];
    ports.extend(
        policy
            .domains
            .iter()
            .filter_map(|d| oracle_entry_port(d).flatten()),
    );
    for host in &hosts {
        let initial = policy.allows_initial(host);
        let redirect = policy.allows_redirect(host, 0);
        for &port in &ports {
            let some_grants = policy.domains.iter().any(|d| oracle_entry_grants(d, port));
            let plainly_granted = policy.domains.iter().any(|d| {
                normalize_domain_pattern(d).as_deref() == Some(d.as_str())
                    && host_matches(host, d)
                    && oracle_entry_grants(d, port)
            });
            let fetch = policy.allows_fetch(host, port);
            assert!(
                !fetch || (initial && some_grants),
                "fetch widened {host}:{port}"
            );
            assert!(
                fetch || !(initial && plainly_granted),
                "fetch refused a granted {host}:{port}"
            );
            let hop = policy.allows_redirect_to(host, port, 0);
            let undeclared_web =
                policy.allow_undeclared_public_redirects && (port == 80 || port == 443);
            assert!(
                !hop || (redirect && (some_grants || undeclared_web)),
                "redirect widened {host}:{port}"
            );
            assert!(
                hop || !(redirect && (plainly_granted || undeclared_web)),
                "redirect refused a granted {host}:{port}"
            );
            let expected =
                policy.allows_tcp(host, port) || fetch || (policy.max_redirects > 0 && hop);
            assert_eq!(
                policy.allows_isolate_tunnel(host, port),
                expected,
                "isolate tunnel rule is not the union for {host}:{port}"
            );
        }
    }
}
/// Plain lowercase ASCII form of `raw` (trimmed, trailing dots dropped), or
/// `None` when it holds anything an IDNA step could reinterpret.
fn plain_ascii(raw: &str) -> Option<String> {
    let text = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    let plain = !text.is_empty()
        && text
            .split('.')
            .all(|label| !label.is_empty() && !label.starts_with("xn--"))
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    plain.then_some(text)
}

/// Independent own-agent decision for plain ASCII hosts and patterns, written
/// without the crate's normalizers: exact match, or a `*.` suffix that matches
/// the bare suffix and its subdomains; `*` never matches. `None` when any
/// input is outside that plain subset.
fn plain_keeps_own_agent(host: &str, patterns: &[String]) -> Option<bool> {
    let host = plain_ascii(host)?;
    let mut keeps = false;
    for raw in patterns {
        let pattern = raw.trim().trim_end_matches('.');
        if pattern == "*" {
            continue;
        }
        keeps |= match pattern.strip_prefix("*.") {
            Some(suffix) => {
                let suffix = plain_ascii(suffix)?;
                host == suffix || host.ends_with(&format!(".{suffix}"))
            }
            None => host == plain_ascii(pattern)?,
        };
    }
    Some(keeps)
}

/// User-agent oracle: the guest's own agent is kept exactly on hosts an
/// approved non-`*` pattern matches, never via `*`, never for a
/// percent-encoded host, and every other request carries the host's agent.
fn check_user_agent(policy: &EgressPolicy) {
    let mut hosts: Vec<String> = vec!["example.com".into(), "127.0.0.1".into(), "localhost".into()];
    for pattern in policy
        .own_user_agent_hosts
        .iter()
        .chain(policy.domains.iter())
    {
        let bare = pattern.strip_prefix("*.").unwrap_or(pattern).to_string();
        hosts.push(format!("a.{bare}"));
        hosts.push(format!("x{bare}"));
        hosts.push(format!("{bare}%41"));
        hosts.push(bare);
    }
    let agent = policy.effective_user_agent();
    for host in &hosts {
        let expected = policy
            .own_user_agent_hosts
            .iter()
            .filter_map(|p| normalize_tcp_host(p))
            .any(|p| host_matches(host, &p));
        assert_eq!(
            policy.keeps_own_user_agent(host),
            expected,
            "own user-agent decision for {host:?}"
        );
        if let Some(independent) = plain_keeps_own_agent(host, &policy.own_user_agent_hosts) {
            assert_eq!(expected, independent, "plain oracle for {host:?}");
        }
        if host.contains('%') {
            assert!(
                !policy.keeps_own_user_agent(host),
                "percent host kept {host:?}"
            );
        }
        assert_eq!(policy.user_agent_for(host, None), agent);
        let sent = policy.user_agent_for(host, Some("guest/1"));
        assert_eq!(
            sent == "guest/1",
            expected || agent == "guest/1",
            "{host:?}"
        );
    }
    if policy
        .own_user_agent_hosts
        .iter()
        .all(|p| normalize_domain_pattern(p).is_none_or(|n| n == ANY_PUBLIC_HOST))
    {
        for host in &hosts {
            assert!(!policy.keeps_own_user_agent(host), "`*` kept {host:?}");
        }
    }
}

/// The `cron_schedule` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/cron_schedule.rs"]
mod cron_oracle;

#[test]
fn fuzz_corpus_cron_schedule_replays() {
    for path in corpus_files("cron_schedule") {
        let bytes = std::fs::read(&path).expect("read");
        cron_oracle::check(&bytes);
    }
}

/// The `host_file_target` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/host_file_target.rs"]
mod host_file_target_oracle;

#[test]
fn fuzz_corpus_host_file_target_replays() {
    for path in corpus_files("host_file_target") {
        let bytes = std::fs::read(&path).expect("read");
        host_file_target_oracle::check(&bytes);
    }
}

#[test]
fn fuzz_corpus_table_setting_seed_parses_and_round_trips() {
    let path = corpus_files("plugin_manifest")
        .into_iter()
        .find(|path| path.ends_with("table-setting.toml"))
        .expect("table-setting.toml seed");
    let text = std::fs::read_to_string(&path).expect("read");
    let manifest = parse(&text).expect("the table seed is a valid manifest");
    let spec = manifest
        .settings
        .iter()
        .find(|spec| spec.key == "mappings")
        .expect("mappings setting");
    assert_eq!(spec.columns.len(), 4);
    let formatted = format_manifest(&manifest).expect("format");
    assert_eq!(parse(&formatted).expect("reparse"), manifest);
}

/// A name widens the address check only to local-network addresses, and only
/// for a name listed (in normalized form) in `local_names`; a listed literal
/// widens only to itself; loopback, link-local and other special addresses
/// are never widened.
fn check_local_names(policy: &EgressPolicy) {
    let addresses: Vec<std::net::IpAddr> = [
        "192.168.1.20",
        "10.0.0.1",
        "172.16.0.1",
        "100.64.0.1",
        "fd00::1",
        "::ffff:10.0.0.1",
        "127.0.0.1",
        "::1",
        "169.254.169.254",
        "fe80::1",
        "0.0.0.0",
        "224.0.0.1",
        "1.1.1.1",
    ]
    .iter()
    .filter_map(|text| text.parse().ok())
    .collect();
    let mut names: Vec<String> = policy.local_names.clone();
    names.extend(policy.local_names.iter().map(|n| format!("a.{n}")));
    names.extend(
        [
            "localhost",
            "example.com",
            "10.0.0.1",
            "[fd00::1]",
            "192.168.1.20",
        ]
        .map(String::from),
    );
    for name in &names {
        let listed = normalize_local_name(name).is_some_and(|normalized| {
            policy
                .local_names
                .iter()
                .any(|entry| normalize_local_name(entry).as_deref() == Some(normalized.as_str()))
        });
        for &ip in &addresses {
            let allowed = policy.allows_ip_for(name, ip);
            // A literal entry binds exactly its own address.
            let same_address = name
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .map_or(true, |literal| canonical_ip(literal) == canonical_ip(ip));
            let expected = policy.allows_ip(ip)
                || (policy.mode == NetworkMode::Outbound
                    && listed
                    && same_address
                    && is_local_network(ip));
            assert_eq!(allowed, expected, "allows_ip_for({name:?}, {ip})");
        }
    }
}

#[path = "../../../fuzz/oracles/setting_destination.rs"]
mod setting_destination_oracle;

// Test code: an unreadable corpus file is a failed test.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_setting_destination_holds_the_oracle() {
    for path in corpus_files("setting_destination") {
        let data = std::fs::read(&path).expect("read");
        setting_destination_oracle::check(&data);
    }
}

#[path = "../../../fuzz/oracles/media_address.rs"]
// Test code: the oracle asserts with `expect`.
#[allow(clippy::expect_used)]
mod media_address_oracle;

// Test code: an unreadable corpus file is a failed test.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_media_address_holds_the_oracle() {
    for path in corpus_files("media_address") {
        let data = std::fs::read(&path).expect("read");
        media_address_oracle::check(&data);
    }
}
