#!/usr/bin/env bash
# Architecture invariants for the ABI v3 plugin host.
#
# Production hosts must not:
#   - link ordinary plugin implementation crates (in-process execution)
#   - select the diagnostic direct-native Cap'n Proto transport
#   - treat a bare manifest id as platform trust
#   - persist grants under a bare manifest id without PluginKey
#   - leave authority revision empty on a product spawn
#
# Physical SQL lowering belongs in database adapter guests. Production hosts
# must not link `bookclerk-plugin-database-*` merely to perform product
# behavior (provision, drop, backup sidecars, secret injection).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

status=0

fail() {
  echo "FAIL: $*" >&2
  status=1
}

ok() {
  echo "ok: $*"
}

for toml in crates/bookclerk-cli/Cargo.toml crates/bookclerkd/Cargo.toml crates/bookclerkd-*/Cargo.toml crates/bookclerk-plugin-host/Cargo.toml; do
  if grep -n 'bundled-plugins' "$toml" >/dev/null; then
    fail "$toml still declares bundled-plugins (in-process product path)"
  else
    ok "$toml has no bundled-plugins feature"
  fi
done

FORBIDDEN_LIBS='^bookclerk_plugin_(source|integration|destination|database)_'
for host in bookclerk-cli bookclerkd bookclerk-plugin-host; do
  tree="$(cargo tree -p "$host" --edges normal --prefix none --format '{lib}')"
  hits="$(grep -E "$FORBIDDEN_LIBS" <<<"$tree" | sort -u || true)"
  if [[ -n "$hits" ]]; then
    echo "FAIL: $host links plugin implementation crates:" >&2
    sed 's/^/  /' <<<"$hits" >&2
    status=1
  else
    ok "$host does not link source/integration/destination/database plugin crates"
  fi
done

# Test-only helpers (signed-in harness state, test signing keys, OIDC
# failpoints, the library modules its integration-test targets reach) sit
# behind each crate's `test-support` feature. Shipped
# binaries name it only under [dev-dependencies], so their normal and build
# graphs never enable it.
for host in bookclerkd bookclerk-cli bookclerk-desktop; do
  tree="$(cargo tree -p "$host" -e features,normal,build --prefix none)"
  hits="$(grep -E 'feature "test-support"' <<<"$tree" | sort -u || true)"
  if [[ -n "$hits" ]]; then
    echo "FAIL: $host enables test-support outside its dev-dependencies:" >&2
    sed 's/^/  /' <<<"$hits" >&2
    status=1
  else
    ok "$host builds without any test-support feature"
  fi
done

# The in-process sqlite engine reaches a host process only in tests: the
# test kits (`bookclerk-db-testkit`, `bookclerk-db-testkit-store`) and the
# sqlite plugin's `host-helpers` open it in process. Shipped binaries and
# helpers spawn the adapter guest instead, so none of them may carry a
# database plugin crate or a test kit in its normal or build graph.
TEST_DB_LIBS='^(bookclerk_db_testkit|bookclerk_db_testkit_store|bookclerk_plugin_database_[a-z_]+)$'
for host in bookclerkd bookclerk-cli bookclerk-desktop bookclerk-media-worker bookclerk-jail bookclerk-workerd; do
  # The desktop binary ships with its `window` feature; without it the
  # binary is a stub that links no host, so check the graph that ships.
  features=()
  [[ "$host" == bookclerk-desktop ]] && features=(--features window)
  tree="$(cargo tree -p "$host" "${features[@]}" -e normal,build --prefix none --format '{lib}')"
  hits="$(grep -E "$TEST_DB_LIBS" <<<"$tree" | sort -u || true)"
  if [[ -n "$hits" ]]; then
    echo "FAIL: $host links an in-process database engine or test kit:" >&2
    sed 's/^/  /' <<<"$hits" >&2
    status=1
  else
    ok "$host links no database plugin crate and no database test kit"
  fi
done

if grep -RIn --include='*.rs' 'DirectNativeDiagnostic\|direct_native_diagnostic' \
  crates/bookclerk-cli/src crates/bookclerkd/src crates/bookclerkd-*/src >/dev/null 2>&1; then
  fail "product binaries mention DirectNativeDiagnostic"
else
  ok "bookclerk / bookclerkd do not select DirectNativeDiagnostic"
fi

prod_hits="$(grep -RIn --include='*.rs' 'SpawnTransport::DirectNativeDiagnostic' \
  crates/bookclerk-plugin-host/src \
  | grep -v 'spawn_plan.rs' \
  | grep -v 'rpc_session.rs' \
  || true)"
if [[ -n "$prod_hits" ]]; then
  # jail.rs may mention it inside #[cfg(test)].
  leftover="$(echo "$prod_hits" | grep -v 'src/jail.rs' || true)"
  if [[ -n "$leftover" ]]; then
    echo "FAIL: production plugin-host selects DirectNativeDiagnostic:" >&2
    echo "$leftover" >&2
    status=1
  else
    ok "plugin-host production spawn does not select DirectNativeDiagnostic"
  fi
else
  ok "plugin-host production spawn does not select DirectNativeDiagnostic"
fi

if grep -RIn --include='*.rs' 'is_platform_plugin_id' crates >/dev/null 2>&1; then
  fail "is_platform_plugin_id reappeared (platform trust must use provenance)"
else
  ok "no is_platform_plugin_id"
fi

if grep -n 'first_party_database_kind' crates/bookclerk-plugin-host/src/jail.rs >/dev/null \
  && grep -n 'is_first_party_local_output' crates/bookclerk-plugin-host/src/jail.rs >/dev/null; then
  ok "extra jail grants require verified first-party identity"
else
  fail "jail extra grants no longer require first-party provenance helpers"
fi

if grep -RIn 'host-owned SQL lowering' docs crates >/dev/null 2>&1; then
  fail "stale 'host-owned SQL lowering' comment remains (lowering belongs in adapters)"
else
  ok "no stale host-owned SQL lowering comments"
fi

if ! grep -n 'grant.plugin_key = plugin_key' crates/bookclerk-plugin-host/src/consent.rs >/dev/null; then
  fail "consent.rs no longer stamps PluginKey onto grants"
else
  ok "grants are stamped with PluginKey"
fi

if ! grep -n 'grant_revision.is_empty()' crates/bookclerk-plugin-host/src/rpc_session.rs >/dev/null; then
  fail "rpc_session.rs no longer fail-closes on an empty authority revision"
else
  ok "product spawn fail-closes on an empty authority revision"
fi

if grep -RIn --include='*.rs' 'publisher_key_id' crates >/dev/null 2>&1; then
  fail "publisher_key_id reappeared (no publisher PKI in the identity model)"
else
  ok "no publisher_key_id"
fi

if grep -RIn --include='*.rs' 'register_builtin_sources\|register_builtin_integrations' \
  crates/bookclerk-plugin-host crates/bookclerk-cli crates/bookclerkd crates/bookclerkd-* >/dev/null 2>&1; then
  fail "register_builtin_* in-process registration reappeared"
else
  ok "no in-process register_builtin_* on hosts"
fi

if grep -n 'coarse jail' crates/bookclerk-plugins/optional/database-postgres/plugin.toml \
    docs/plugins/registry.md >/dev/null 2>&1; then
  fail "postgres/native docs still describe coarse jail outbound"
else
  ok "native postgres networking is SDK sockets, not coarse jail"
fi

if grep -A20 'pub fn bind_socket_proxy' crates/bookclerk-workerd/src/unix_bind.rs \
    | grep -q 'SOCKET_PROXY_ABSTRACT_PREFIX'; then
  fail "socket proxy still binds an abstract socket (nested Landlock ABI 6 scopes those out)"
else
  ok "native SOCKET_PROXY is a pathname (nested Landlock can connect)"
fi

if grep -B8 'NESTED_NATIVE_JAIL_ENV, "1"' crates/bookclerk-plugin-host/src/spawn_stdio.rs \
    | grep -q 'Start::Confined'; then
  fail "nested native jail is still gated on outer confinement"
else
  ok "nested native jail is requested for native-behind-workerd"
fi

if grep -B5 'NESTED_NATIVE_JAIL_ENV, "1"' crates/bookclerk-plugin-host/src/spawn_stdio.rs \
    | grep -q 'cfg(unix)'; then
  fail "nested native jail is still Unix-only (Windows native guests need nested Deny)"
else
  ok "nested native jail is requested on every OS"
fi

if grep -A12 'fn use_socket_proxy' crates/bookclerk-plugin-sdk/src/http.rs \
    | grep -q 'not(unix)'; then
  fail "SDK HTTP still treats SOCKET_PROXY as Unix-only"
else
  ok "SDK HTTP honors SOCKET_PROXY on Unix and Windows"
fi

if ! grep -n 'allow(unsafe_code)' crates/bookclerk-sandbox/src/link.rs >/dev/null 2>&1 \
  || ! grep -n 'CreateNamedPipeW' crates/bookclerk-sandbox/src/link.rs >/dev/null 2>&1; then
  fail "Windows named-pipe CreateNamedPipe is missing allow(unsafe_code)"
else
  ok "host sibling links create named pipes under allow(unsafe_code)"
fi

if grep -B2 'impl GrantedListener for tokio::net::UnixListener' crates/bookclerk-workerd/src/granted.rs \
    | grep -q 'cfg(unix)'; then
  ok "GRANTED UnixListener is Unix-only"
else
  fail "GRANTED UnixListener is compiled on Windows (tokio UnixListener is Unix-only)"
fi

if grep -n 'fn front_door_unavailable' crates/bookclerk-plugin-host/src/spawn_plan.rs >/dev/null \
  && grep -n 'refusing to start plugin' crates/bookclerk-plugin-host/src/spawn_plan.rs >/dev/null; then
  ok "missing workerd front door fail-closes in every isolation mode"
else
  fail "missing workerd front door no longer fail-closes"
fi

if grep -n 'upsert_event_subscriber(&node_id, &plugin.manifest.id' crates/bookclerkd/src/event_worker.rs >/dev/null; then
  fail "event catalog still keys discovered plugins on the display alias"
else
  ok "event catalog keys discovered plugins on PluginKey"
fi

if grep -n 'upsert_event_subscriber(&node_id, integration.id()' crates/bookclerkd/src/event_worker.rs >/dev/null; then
  fail "event catalog still keys loaded integrations on the display alias"
else
  ok "event catalog keys loaded integrations on PluginKey"
fi

if grep -n 'plugin_id: plugin.manifest.id.clone()' crates/bookclerkd-auth/src/oidc.rs >/dev/null; then
  fail "OIDC ownership still keys on the display alias"
else
  ok "OIDC plugin-owned clients key on PluginKey"
fi

if grep -n 'socket_proxy::spawn_windows' crates/bookclerk-workerd/src/main.rs >/dev/null 2>&1 \
  || grep -n 'CreateNamedPipe' crates/bookclerk-workerd/src/*.rs >/dev/null 2>&1; then
  fail "bookclerk-workerd binds a named-pipe accept loop (sibling links are host-created)"
else
  ok "bookclerk-workerd does not bind a named-pipe accept loop"
fi

if ! grep -n 'InheritedDuplex::open' crates/bookclerk-workerd/src/main.rs >/dev/null 2>&1; then
  fail "native-behind-workerd does not open the host-inherited sibling link"
else
  ok "native-behind-workerd opens the host-inherited sibling link"
fi

# Native guests must not open ambient TCP (reqwest::Client) in product src.
hits="$(find crates/bookclerk-plugins/optional crates/bookclerk-enrich/src \
  crates/bookclerk-audible-catalog/src \
  -name '*.rs' ! -path '*/tests/*' -print0 \
  | xargs -0 grep -n 'reqwest::Client' || true)"
if [[ -n "$hits" ]]; then
  echo "FAIL: ambient reqwest::Client remains in native guest / enrich src:" >&2
  echo "$hits" >&2
  status=1
else
  ok "native storefront/enrich HTTP is not ambient reqwest::Client"
fi

if grep -A25 'fn overlay_postgres_url' crates/bookclerk-plugin-host/src/consent.rs \
    | grep -q 'overlay_database_slot_matches'; then
  ok "postgres host overlay is PluginKey-aware"
else
  fail "postgres host overlay still keys only on the display alias"
fi

# A deployed instance's network host (S3 `endpoint`, Audiobookshelf
# `base_url`) is approved through a `network = "fetch"` setting on the
# consent form, never granted behind the operator's back by a host overlay.
if grep -q 'fn overlay_deployed_endpoint\|deployed_endpoint' crates/bookclerk-plugin-host/src/consent.rs; then
  fail "a host overlay grants a deployed instance's endpoint; approve it as a network setting instead"
else
  ok "deployed endpoints are approved as network settings, not host overlays"
fi

if grep -q 'fn overlay_s3_endpoint\|fn overlay_audiobookshelf_url' crates/bookclerk-plugin-host/src/consent.rs; then
  fail "per-plugin host overlays (S3 / Audiobookshelf) are back; plugins declare endpoints in their instance document"
else
  ok "no per-plugin host overlay keys on a config table or display alias"
fi

if grep -A20 'fn overlay_unique_occupant' crates/bookclerk-plugin-host/src/consent.rs \
    | grep -q 'resolve_plugin_slot'; then
  ok "host overlays uniquify occupancy so duplicate aliases cannot inherit URLs"
else
  fail "host overlays still match every same-alias install"
fi

# Hosts load guests from this host's present deployments, one spawn per
# plugin instance, and never from a config table or by scanning aliases.
for loader in load_sources load_integrations load_destinations; do
  if grep -A40 "pub async fn ${loader}" crates/bookclerk-plugin-host/src/host_control_plane.rs \
      | grep -q 'prepare_open_for_instance' \
    && grep -A40 "pub async fn ${loader}" crates/bookclerk-plugin-host/src/host_control_plane.rs \
      | grep -q 'present'; then
    ok "${loader} spawns present deployments by plugin instance"
  else
    fail "${loader} no longer spawns from present deployments by plugin instance"
  fi
done

if grep -q 'config\.sources\|config\.output\.local\|config\.output\.s3\|config\.integrations\.plugins' \
    crates/bookclerk-plugin-host/src/host_control_plane.rs \
    crates/bookclerk-plugin-host/src/deployment.rs \
    crates/bookclerk-plugin-host/src/instance_bindings.rs; then
  fail "host loading reads plugin tables from config.toml again"
else
  ok "host loading has no config.toml plugin tables to fall back to"
fi

if grep -n 'not(unix)' crates/bookclerk-plugin-sdk/src/pass_fd.rs \
    | grep -q . \
    && grep -A20 'pub fn fd_proc_path' crates/bookclerk-plugin-sdk/src/pass_fd.rs \
    | grep -q 'not(unix)'; then
  ok "fd_proc_path compiles on non-Unix"
else
  fail "fd_proc_path is Unix-only and will not compile on Windows"
fi

if grep -A40 'pub async fn mediated_socket_dir' \
    crates/bookclerk-plugins/optional/database-postgres/src/socket_mediate.rs \
    | grep -q 'cannot splice sqlx through SOCKET_PROXY'; then
  ok "postgres SOCKET_PROXY fail-closes on non-Unix"
else
  fail "postgres still returns ambient TCP URLs when SOCKET_PROXY is set on Windows"
fi

if grep -A35 'pub async fn mediated_socket_dir' \
    crates/bookclerk-plugins/optional/database-postgres/src/socket_mediate.rs \
    | grep -q 'nested_native_jail_requested'; then
  ok "postgres fail-closes nested Deny without SOCKET_PROXY"
else
  fail "postgres still returns ambient TCP URLs under nested jail without SOCKET_PROXY"
fi

# A plugin's own databases open when its guest starts, from the grant the
# session was spawned under; the spawn looks that grant up by PluginKey.
if grep -A35 'pub(crate) async fn open_granted' \
    crates/bookclerk-plugin-host/src/host/database.rs \
    | grep -q 'granted_database_bindings(owner.grant())' \
    && grep -q 'spawn_grant(&config.paths().files_dir, plugin)' \
      crates/bookclerk-plugin-host/src/spawn_stdio.rs \
    && grep -A20 'pub fn require_grant' crates/bookclerk-plugin-host/src/consent.rs \
    | grep -q 'get_by_plugin_key'; then
  ok "plugin databases open from the session's PluginKey grant"
else
  fail "plugin databases do not open from the session's PluginKey grant"
fi

if grep -A35 'pub(crate) async fn open_granted' \
    crates/bookclerk-plugin-host/src/host/database.rs \
    | grep -q '&self.store, owner.id()'; then
  ok "plugin databases are owned by the session PluginKey"
else
  fail "plugin databases are not keyed on the session PluginKey"
fi

# Session lookups match through `SlotGuest::matches`, which compares the
# occupancy identity of a resident session or a sleeping guest's captured one.
if grep -A30 'pub fn plugin_session' crates/bookclerk-plugin-host/src/host/destination.rs \
    | grep -q 'guest.matches(plugin_id)' \
  && grep -A12 'fn matches(&self, plugin_id: &str)' crates/bookclerk-plugin-host/src/host/destination.rs \
    | grep -c 'identity_matches_occupancy' | grep -qx 2; then
  ok "destination plugin_session occupancy is PluginKey-aware"
else
  fail "destination plugin_session still looks up only plugin_instance_key(alias)"
fi

if grep -A20 'pub(crate) fn plugin_binding_unit_ref' \
    crates/bookclerk-plugin-host/src/host/database.rs \
    | grep -q 'plugin_database_owner_leaf'; then
  ok "sqlite plugin databases use PluginKey fs_id"
else
  fail "sqlite plugin-databases path still joins the raw owner id"
fi

if grep -B1 'fd_proc_path, recv_passed_fd' \
    crates/bookclerk-plugin-sdk/src/fetch_dir.rs | grep -q 'cfg(unix)'; then
  ok "SDK fetch_dir recv_passed_fd import is Unix-only"
else
  fail "fetch_dir imports recv_passed_fd on Windows (unused import under clippy -D warnings)"
fi

# `Client::new()` shares one default client per process; `build_default`
# builds it and holds the fail-closed branch.
if grep -A20 'fn build_default()' crates/bookclerk-plugin-sdk/src/http.rs \
    | grep -q 'nested_native_jail_requested'; then
  ok "SDK HTTP Client::new fail-closes under nested Deny instead of ambient TCP"
else
  fail "SDK HTTP Client::new still falls back to ambient reqwest when the proxy fails"
fi

if grep -B2 'static SOCKET_PROXY_ENV_LOCK' crates/bookclerk-plugin-sdk/src/net.rs \
    | grep -q 'unix, feature = "http"'; then
  ok "SOCKET_PROXY_ENV_LOCK is not unused on Windows without http tests"
else
  fail "SOCKET_PROXY_ENV_LOCK is cfg(test) on Windows and fails clippy --all-targets"
fi

if grep -A25 'pub fn upsert' crates/bookclerk-plugin-host/src/consent.rs \
    | grep -q 'g.plugin_key.is_empty() && g.plugin_id == grant.plugin_id'; then
  ok "grant upsert matches keyless rows by alias only"
else
  fail "grant upsert can still replace a PluginKey grant via alias"
fi

if grep -A20 'for plugin_id in &enabling' crates/bookclerkd/src/api.rs \
    | grep -q 'or_else'; then
  fail "daemon enable still falls back to the first duplicate alias"
else
  ok "daemon enable consent uses resolve_plugin_ref only"
fi

if grep -A25 'apply_setting_overrides(&mut cfg, &pairs)' crates/bookclerkd/src/api.rs \
    | grep -q 'stamp_settings_occupancy'; then
  ok "settings enable stamps occupancy PluginKey"
else
  fail "settings enable still persists alias occupancy"
fi

if grep -A8 'cannot stamp occupancy for enable' crates/bookclerkd/src/api.rs \
    | grep -q 'BAD_REQUEST'; then
  ok "settings occupancy stamp fail-closes when the occupant cannot be resolved"
else
  fail "settings enable still writes config when occupancy stamp cannot resolve"
fi

if grep -A20 'fn stamp_settings_occupancy' crates/bookclerkd/src/api.rs \
    | grep -q 'resolve_plugin_ref'; then
  ok "settings occupancy stamp resolves PluginKey uniquely"
else
  fail "settings occupancy stamp helper is missing"
fi

if grep -n 'stamp_occupancy_plugin_key' crates/bookclerk-cli/src/commands/plugins.rs >/dev/null; then
  ok "CLI enable stamps occupancy PluginKey"
else
  fail "CLI enable no longer stamps occupancy PluginKey"
fi

if grep -A20 'for id in disabled_targets' crates/bookclerkd/src/api.rs \
    | grep -q 'occupancy_names_alias'; then
  ok "settings database disable resolves occupancy via unique alias / PluginKey"
else
  fail "settings database disable still string-equals the occupancy field"
fi

if grep -A40 'pub fn parse(s: &str)' crates/bookclerk-config/src/database.rs \
    | grep -q 'rsplit_once'; then
  fail "DatabasePluginKind::parse still derives kind from PluginKey fragments"
else
  ok "DatabasePluginKind::parse is bare kind tokens only"
fi

if grep -n 'adapter_plugin_key' crates/bookclerk-library-schema/src/migrations/unreleased_ops.rs >/dev/null; then
  ok "plugin_databases persists adapter PluginKey"
else
  fail "plugin_databases is missing adapter_plugin_key"
fi

if grep -n 'with_persisted_and_effective' crates/bookclerk-plugin-host/src/rpc_session.rs >/dev/null; then
  ok "spawn separates persisted grant_revision from effective authority_revision"
else
  fail "spawn still hashes the overlaid grant as both revisions"
fi

if grep -nE 'same_alias_different_.*coexist' crates >/dev/null 2>&1; then
  fail "same-alias coexistence tests remain"
else
  ok "no supported same-alias coexistence tests"
fi

if grep -n 'allow_unsigned' crates docs >/dev/null 2>&1; then
  fail "allow_unsigned terminology remains"
else
  ok "unsigned publisher terminology was renamed"
fi

if grep -nE 'peel_plugin_state|restore_plugin_state' crates >/dev/null 2>&1; then
  fail "install-root data/tmp preservation remains"
else
  ok "install-root data/tmp preservation was removed"
fi

if grep -n 'reqwest::Client' crates/bookclerk-storage/src >/dev/null 2>&1; then
  fail "bookclerk-storage still uses ambient reqwest::Client"
else
  ok "S3 storage HTTP is not ambient reqwest::Client"
fi

if grep -A25 'fn overlay_discovered_plugins' crates/bookclerk-plugin-host/src/spawn_stdio.rs \
    | grep -q 'discover_plugins(config)'; then
  fail "spawn overlay occupancy still re-hashes every install via discover_plugins"
else
  ok "spawn overlay occupancy uses a lightweight scan"
fi

exit "$status"
