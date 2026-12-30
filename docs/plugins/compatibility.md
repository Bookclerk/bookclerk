# Workers compatibility

A plugin with `runtime = "workerd"` is written like a Cloudflare Worker and
runs on Cloudflare's own `workerd`, but not every Workers feature exists
here. This page lists, for the `workerd` this release pins, what a plugin
may declare and what happens to it.

Each row has one of these states:

| State | Meaning |
| --- | --- |
| **Supported** | It works, and the linked check or test covers it. |
| **Clamped** | Accepted, then lowered to the host's cap or this release's pin. |
| **Rejected** | `bookclerk-plugin check` and loading the plugin both fail. |
| **Not supported** | It isn't there. Declaring it is refused, or the value never reaches the plugin; the row says which. |

[plugin.toml](manifest.md) explains each key, and
[Entrypoints, events and the ABI](abi.md) each entrypoint and binding.

## Compatibility date

| `[workerd].compatibility_date` | State | Checked by |
| --- | --- | --- |
| On or before the pin | **Supported**: passed to `workerd` unchanged | [`older_and_equal_dates_pass_through_newer_falls_back`](../../crates/bookclerk-plugin-manifest/src/workerd_contract.rs), [`workerd_author_storefront_vectors_on_an_old_compatibility_date`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| After the pin | **Clamped**: a warning, then the plugin runs at the pin | [`materialize_falls_back_when_compatibility_date_is_newer_than_pin`](../../crates/bookclerk-workerd/src/config.rs) |
| Not a real `YYYY-MM-DD` date | **Rejected** | [`rejects_unpadded_and_impossible_dates`](../../crates/bookclerk-plugin-manifest/src/workerd_contract.rs) |

The pin's date is in [plugin.toml](manifest.md#workerd).

## Compatibility flags

A plugin chooses runtime behavior with its date, not with flags. The only
flags a plugin may name are the two a Python plugin must have:

```toml
compatibility_flags = ["python_workers", "disable_python_external_sdk"]
```

| `[workerd].compatibility_flags` | State | Checked by |
| --- | --- | --- |
| None, in a JavaScript or Wasm plugin | **Supported** | [`workerd_author_conformance_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| Both Python flags, in a plugin with a Python module | **Supported**, and required: the host never adds them for you | [`python_flags_are_a_required_pair`](../../crates/bookclerk-plugin-manifest/src/workerd_contract.rs), [`a_python_storefront_signs_in_scans_and_fetches`](../../crates/bookclerk-plugin-e2e/tests/workerd_python_storefront.rs) |
| One Python flag without the other, or either without a Python module | **Rejected** | [`python_flags_are_a_required_pair`](../../crates/bookclerk-plugin-manifest/src/workerd_contract.rs) |
| `experimental` | **Rejected**: the host uses it for its own isolates, and no plugin may | [`experimental_is_host_only_and_unknown_flags_fail`](../../crates/bookclerk-plugin-manifest/src/workerd_contract.rs) |
| Any other flag, such as `nodejs_compat` | **Rejected** | [`compatibility_flags_allowlist_and_python_pair`](../../crates/bookclerk-plugin-manifest/src/types.rs) |

A flag turns on behavior nobody here has tested against the host's bridge,
network gate and SDKs, so a new one joins the list only with a test that
needs it. To get a behavior Cloudflare has switched on by default, raise
`compatibility_date` instead.

## Module types

| Module | State | Checked by |
| --- | --- | --- |
| `.js`, `.mjs` (`type` `js`, `javascript`, `esm` or `esmodule`) | **Supported** | [`workerd_author_conformance_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| `.py` (`python`) | **Supported** | [`a_python_storefront_signs_in_scans_and_fetches`](../../crates/bookclerk-plugin-e2e/tests/workerd_python_storefront.rs) |
| `.wasm` (`wasm`) | **Supported** | [`staged_first_party_plugins_describe`](../../crates/bookclerk-plugin-e2e/tests/staged_plugins.rs) (the `echo_workerd_rust` example) |
| `.json` (`json`) | **Supported** | [`a_kv_namespace_and_a_database_outlive_the_plugin_and_the_host`](../../crates/bookclerk-plugin-e2e/tests/workerd_durable_state.rs) |
| A `type` that doesn't match the file's extension | **Rejected** | [`module_type_must_match_extension_and_unimplemented_extensions_stay_open`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `.ts` | **Rejected** as "not implemented yet": bundle to JavaScript first | [`module_type_must_match_extension_and_unimplemented_extensions_stay_open`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| Text, binary data and other extensions | **Rejected** in `[[modules]]` or `main_module`; other files in the modules folder are left out | The same test |

## Manifest keys

A key this page doesn't list is **rejected**, at the top level and inside
every table, so a typo or a setting copied from `wrangler.toml` fails
instead of being ignored
([`legacy_kind_and_methods_keys_are_rejected`](../../crates/bookclerk-plugin-manifest/src/types.rs)).

| Keys | State | Checked by |
| --- | --- | --- |
| `api_version` | **Supported**: `3` only | [`api_version_2_is_rejected`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `id`, `name`, `description`, `version`, `logo` | **Supported** | [`parse_workerd_echo`](../../crates/bookclerk-plugin-manifest/src/types.rs), [`logo_https_ok`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `runtime`, `workerd`, `modules` | **Supported** | [`parse_workerd_echo`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `command`, `args` | **Supported** with `runtime = "native"` only | [`parse_echo_native_rust_fixture`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `theme` | **Supported** with `runtime = "data"` only: a [theme](themes.md) has no code, so nothing of it runs on `workerd` | [`validate_manifest_matches_shared_cases`](../../crates/bookclerk-plugin-tools/tests/tools_conformance.rs) |
| `entrypoints`, `triggers`, `events`, `queues` | **Supported**: see [Entrypoints](#entrypoints) and [Triggers](#triggers) | The rows there |
| `settings`, `vars` | **Supported**: [`env.CONFIG`](#bindings) | [`a_setting_the_manifest_does_not_declare_is_not_delivered`](../../crates/bookclerk-plugin-e2e/tests/workerd_storefront_settings.rs) |
| `databases`, `kv_namespaces`, `buckets`, `metrics`, `secrets`, `sockets`, `webhooks`, `oauth`, `work_fs`, `bindings` | See [Bindings](#bindings) | The rows there |
| `capabilities` | **Supported**: [the network grant](capabilities.md) and host values | [`a_jailed_isolate_reaches_granted_hosts_only_through_the_host`](../../crates/bookclerk-plugin-e2e/tests/workerd_isolate_egress.rs), [`host_env_and_files_parse_into_the_bindings_view`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `link_codes` | **Supported** when the plugin consumes the queue it names and asks for `patrons:write` ([Link codes](abi.md#link-codes-link_codes)) | [`link_codes_are_offered_only_with_the_scope_to_use_them_up`](../../crates/bookclerkd/src/event_worker.rs) |
| `account_permissions` | **Supported** with the `storefront` entrypoint ([Account permissions](abi.md#account-permissions)) | [`a_fetch_names_a_service_only_with_its_owners_permission`](../../crates/bookclerk-plugin-host/src/host/source.rs) |
| `media`, `source_ids`, `acquire`, `credentials`, `metadata`, `metadata_files`, `notifier`, `notifications`, `ingress`, `provisioning`, `observability`, `ai`, `cli`, `oidc` | **Supported**: Bookclerk's own tables, which describe an entrypoint to the host | [`fuzz_corpus_plugin_manifest_round_trips`](../../crates/bookclerk-plugin-manifest/tests/fuzz_corpus.rs), [`cli_and_oidc_tables_require_their_entrypoints`](../../crates/bookclerk-plugin-manifest/src/types.rs) |

## Entrypoints

Every name below is **supported** in `entrypoints`. A repeated or unknown
name is **rejected**
([`duplicate_entrypoints_and_unknown_names_are_rejected`](../../crates/bookclerk-plugin-manifest/src/types.rs)).

| Entrypoint | Checked by |
| --- | --- |
| `storefront` | [`device_access_signs_in_and_scans_through_the_access_app`](../../crates/bookclerk-plugin-e2e/tests/workerd_storefront_settings.rs), [`a_python_storefront_signs_in_scans_and_fetches`](../../crates/bookclerk-plugin-e2e/tests/workerd_python_storefront.rs) |
| `storage` | [`workerd_author_conformance_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| `databaseAdapter` | [`workerd_author_database_adapter_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| `remoteLibrary` | [`a_running_guests_history_counts_for_the_linked_patron_once`](../../crates/bookclerk-plugin-e2e/tests/workerd_listening_history.rs) |
| `cli` | [`workerd_author_storefront_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| `oidc` | [`oidc_clients_roundtrip`](../../crates/bookclerk-plugin-abi/src/rpc.rs) (wire only) |
| `metadata`, `mediaDownload`, `metadataFiles`, `ai` | [`staged_first_party_plugins_describe`](../../crates/bookclerk-plugin-e2e/tests/staged_plugins.rs), [`test-invoke.mjs`](../../packages/plugin-sdk/scripts/test-invoke.mjs) |
| `notifier` | [`a_plaintext_relay_gets_the_branded_message`](../../crates/bookclerk-plugin-e2e/tests/workerd_email_notifier.rs) |
| `ingress` | [`test_ingress_defaults_and_dispatch`](../../packages/plugin-sdk-python/tests/test_workerd_entrypoints.py) |
| `provisioning` | [`test-invoke.mjs`](../../packages/plugin-sdk/scripts/test-invoke.mjs) |
| `observabilityDestination` | [`the_otlp_destination_delivers_through_the_pipeline`](../../crates/bookclerk-plugin-e2e/tests/workerd_otlp_destination.rs) |

## Triggers

| Trigger | State | Checked by |
| --- | --- | --- |
| `[triggers] crons` → `scheduled()` | **Supported**: up to 8 five-field UTC schedules | [`a_scheduled_job_runs_the_handler_and_a_dropped_schedule_is_a_no_op`](../../crates/bookclerkd/src/cron_worker.rs), [`test-invoke.mjs`](../../packages/plugin-sdk/scripts/test-invoke.mjs) |
| `crons` beside `storefront`, `storage`, `databaseAdapter` or `ingress` | **Rejected** | [`cron_triggers_are_rejected_beside_a_registry_entrypoint`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `L`, `W`, `#`, `@daily` and seconds in a schedule | **Rejected** | [`rejects_bad_input`](../../crates/bookclerk-plugin-manifest/src/cron.rs) |
| `[triggers] jobs` → `job()` | **Supported** | [`workerd_author_job_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| `[[events.consumers]]` → `event()` | **Supported** | [`workerd_author_event_batch_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| `[[queues.consumers]]` → `queue()` | **Supported** | [`queue_consumer_alone_is_a_valid_trigger`](../../crates/bookclerk-plugin-manifest/src/types.rs), [`test-entrypoints.mjs`](../../packages/plugin-sdk/scripts/test-entrypoints.mjs) |
| Socket messages → `webSocketMessage()` | **Supported** with `[sockets]` | [`workerd_author_socket_message_vectors`](../../crates/bookclerk-workerd/tests/conformance.rs) |
| Answered webhooks → `webhookRequest()` | **Supported** with `[[webhooks]]` | [`answers_run_beside_the_queue_and_end_with_the_sender`](../../crates/bookclerk-plugin-host/tests/webhook_answers.rs), [`test-invoke.mjs`](../../packages/plugin-sdk/scripts/test-invoke.mjs) |
| `tail()` | **Supported** on an `observabilityDestination` | [`a_tail_consumer_receives_finished_work_with_its_logs`](../../crates/bookclerk-plugin-e2e/tests/workerd_tail_consumer.rs) |
| A public `fetch()` handler | **Not supported**: a plugin has no public address, and the host never calls one. Use `[[webhooks]]` | No check: nothing dispatches it |
| `email()` | **Not supported**: the host never calls one | No check: nothing dispatches it |

## Bindings

The operator approves each binding, and one that wasn't approved is absent
from `env`.

| Binding | State | Checked by |
| --- | --- | --- |
| `[vars]` → `env.CONFIG` | **Supported**: one object, not one variable per key | [`another_access_value_signs_in_and_scans_at_the_store`](../../crates/bookclerk-plugin-e2e/tests/workerd_storefront_settings.rs) |
| `[secrets]` → `env.SECRETS` | **Supported** | [`the_otlp_destination_delivers_through_the_pipeline`](../../crates/bookclerk-plugin-e2e/tests/workerd_otlp_destination.rs) |
| `[[kv_namespaces]]` | **Supported**. A value holds at most 1 MiB and a namespace at most 1,000,000 keys; a higher limit is **rejected** | [`a_kv_namespace_and_a_database_outlive_the_plugin_and_the_host`](../../crates/bookclerk-plugin-e2e/tests/workerd_durable_state.rs), [`kv_namespace_is_implemented_and_validates_its_rows`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `[[databases]]` | **Supported** in every call, up to 8. **Not supported** when another library's branch runs the plugin for it, while its settings are being checked, or in guided setup: the binding is absent there | [`a_second_scan_sends_only_what_changed_since_the_first`](../../crates/bookclerk-plugin-e2e/tests/workerd_storefront_settings.rs), [`a_restarted_remote_library_sends_only_what_changed`](../../crates/bookclerk-plugin-e2e/tests/workerd_remote_library_state.rs), [`a_kv_namespace_and_a_database_outlive_the_plugin_and_the_host`](../../crates/bookclerk-plugin-e2e/tests/workerd_durable_state.rs), [`database_bindings_validate_names_and_uniqueness`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `[[buckets]]` | **Supported**, up to 8 | [`only_approved_and_mapped_bindings_are_handed_out`](../../crates/bookclerk-plugin-host/src/bucket_binding_tests.rs), [`objects_land_under_the_prefix_and_read_back`](../../crates/bookclerk-plugin-host/src/bucket_binding_tests.rs) |
| `[[queues.producers]]` | **Supported** | [`send_and_send_batch_write_queue_rows`](../../crates/bookclerk-plugin-host/src/queue_producer.rs) |
| `[[events.producers]]` → `env.EVENTS` | **Supported**. An event type the host sends itself is **rejected** | [`publish_writes_the_outbox_and_coalesces_duplicates`](../../crates/bookclerk-plugin-host/src/event_publisher.rs), [`host_event_types_cannot_be_produced_by_plugins`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| `[[metrics.datasets]]` | **Supported** | [`only_approved_datasets_are_bound`](../../crates/bookclerk-plugin-host/src/metrics_dataset_tests.rs) |
| `[sockets]` → `env.SOCKETS` | **Supported** with outbound network | [`sockets_is_handed_out_only_when_declared_and_granted`](../../crates/bookclerk-plugin-host/src/socket_broker_tests.rs) |
| `[[webhooks]]` → `env.WEBHOOKS` | **Supported**, up to 8 | [`the_binding_follows_manifest_grant_and_session`](../../crates/bookclerk-plugin-host/src/webhook_binding_tests.rs) |
| `[ai] calls` → `env.AI` | **Supported** | [`run_requires_a_live_ai_grant_and_a_valid_run`](../../crates/bookclerk-workerd/src/granted.rs) |
| `[notifications]` → `env.NOTIFY` | **Supported** | [`a_declared_type_is_stamped_by_the_host_and_stored`](../../crates/bookclerk-plugin-host/src/notify_raiser.rs) |
| `[bindings.*]` → `env.ACTIVITY`, `env.PATRONS`, `env.LIBRARY`, `env.DISCOVER` | **Supported** | [`each_call_needs_its_own_scope`](../../crates/bookclerk-plugin-host/src/activity_binding_tests.rs), [`one_patrons_holdings_need_the_scope_that_says_who`](../../crates/bookclerk-plugin-host/src/library_binding_tests.rs) |
| `[oauth]` | **Supported** as a declaration: the host serves the sign-in, and `env.OAUTH` stays empty | [`validate_describe_rejects_oauth_without_binding`](../../crates/bookclerk-plugin-host/src/consent.rs) |
| `[work_fs]` → `env.WORK_FS` | **Not supported**: refused in a workerd plugin. Use `[[buckets]]` for files, and `[[databases]]` or `[[kv_namespaces]]` for state | [`a_workerd_plugin_cannot_ask_for_a_work_filesystem`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| Two bindings with one name | **Rejected** | [`custom_bindings_collide_across_tables`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| Durable Objects, service bindings, static assets, Workflows, Hyperdrive, Vectorize, Browser Rendering and other Cloudflare bindings | **Not supported**: their `wrangler.toml` tables are unknown keys, so they are refused | [`legacy_kind_and_methods_keys_are_rejected`](../../crates/bookclerk-plugin-manifest/src/types.rs) (unknown keys) |

## Limits

| Limit | State | Checked by |
| --- | --- | --- |
| `[workerd.limits] subrequests` | **Clamped** to 1,000; 50 when unset or `0`. Counted for each `fetch()` ([below](#subrequests-count-per-fetch)) | [`workerd_limits_over_cap_are_clamped`](../../crates/bookclerk-plugin-manifest/src/types.rs), [`egress_policy_json_includes_clamped_subrequests`](../../crates/bookclerk-workerd/src/config.rs) |
| `[workerd.limits] cpu_ms` | **Clamped** to 120,000; 30,000 when unset or `0`. `workerd` doesn't enforce it here; the [jail's CPU rate](capabilities.md#workerd-limits) is what holds a plugin back | [`workerd_limits_over_cap_are_clamped`](../../crates/bookclerk-plugin-manifest/src/types.rs) |
| Any other key in `[workerd.limits]` | **Rejected** | Unknown keys, as in [Manifest keys](#manifest-keys) |
| Redirects followed by one `fetch()` | **Supported**: up to 10, each host checked against the grant | [`workerd_redirect_to_private_denied_even_with_public_redirect_flag`](../../crates/bookclerk-workerd/tests/connect_gateway.rs), [`wildcard_and_redirect_policy`](../../crates/bookclerk-plugin-manifest/src/egress.rs) |

### Subrequests count per `fetch()`

Cloudflare counts every subrequest a Worker makes while it handles one
invocation. Bookclerk counts one `fetch()` and the redirects it follows,
and the next `fetch()` starts again at zero. That stays so by decision:

- One call from the host can be a scan of a whole library, which needs a
  request for every page. A count across the call would stop large
  libraries at the default of 50, and a limit high enough for them would
  limit nothing.
- What a plugin may reach is the operator's network grant, and how long a
  call may run is its deadline. Neither depends on the count.

So the budget stops one request from bouncing through endless redirects.
It doesn't stop a plugin from making many requests: keep to the store's own
rate limits yourself.

## Next steps

- [Coming from Cloudflare Workers](abi.md#coming-from-cloudflare-workers):
  the same ideas, name by name.
- [Working within database limits](database-limits.md): the caps on
  `[[databases]]` queries and results.
- [Packaging → Cloudflare workerd pin](../contributing/packaging.md#cloudflare-workerd-pin):
  how the pin moves.
