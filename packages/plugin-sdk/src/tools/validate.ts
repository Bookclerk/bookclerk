/**
 * `plugin.toml` semantic validation (mirrors `bookclerk-plugin-manifest` rules).
 *
 * Used by `bookclerk-plugin check|fmt|package` and the sparse-workerd smoke path.
 */

import {
  MAX_CRON_BYTES,
  MAX_WEBHOOK_BODY_BYTES,
  MAX_WEBHOOK_HEADERS,
  MAX_WEBHOOK_NAME_BYTES,
  MAX_WEBHOOK_RESPONSE_MS,
} from "../abi.js";
import { isValidALabel } from "./idna.js";
import { RESERVED_SOURCE_LABELS, SOURCE_LABEL } from "../storefront.js";

/**
 * Parsed `plugin.toml` shape accepted by the TypeScript author tools.
 *
 * Field names match the TOML keys (snake_case), not the Workers RPC wire
 * (camelCase). See `docs/plugins/README.md` for the full manifest contract.
 */
export type Manifest = {
  /** ABI version declared in `plugin.toml`; must be `3`. */
  api_version: number;
  /** Globally unique plugin id matching `[a-z0-9_]{2,32}` (no leading/trailing `_`). */
  id: string;
  /** Optional operator-facing display name when it differs from `id`. */
  name?: string;
  /** One plain sentence saying what the plugin is for, shown in Settings (at most 300 characters). */
  description?: string;
  /** Semver-ish package version embedded in release archive filenames. */
  version?: string;
  /** Remote `http(s)` URL or relative image path under the plugin root for the brand logo. */
  logo?: string;
  /** Guest runtime; defaults to `native` when omitted (`workerd` for Workers RPC isolates). */
  runtime?: string;
  /** Native executable path relative to the plugin root (required when `runtime = "native"`). */
  command?: string;
  /** Extra argv appended after `command` when spawning the native guest. */
  args?: string[];
  /**
   * Named entrypoints the guest exports (`storefront`, `storage`,
   * `databaseAdapter`, `remoteLibrary`, `cli`, `oidc`, `metadata`, `covers`,
   * `metadataFiles`, `notifier`, `ai`). Triggers for the
   * default entrypoint live under `[triggers]` / `[[events.consumers]]`.
   */
  entrypoints?: string[];
  /**
   * `[media]` — the work kinds and edition carriers a storefront or metadata
   * provider works with. Required for those plugins, forbidden for others.
   */
  media?: {
    /** Work kinds the plugin reports (`book`, `podcast`). */
    works?: string[];
    /** Carriers it reports in scans, catalog search and metadata (`audio`, `ebook`, `print`). */
    lists?: string[];
    /** Carriers `fetchTitle` can deliver; a subset of `lists`, storefronts only. */
    fetches?: string[];
  };
  /**
   * `[source_ids]` — the sources whose own public ids the plugin reports for
   * a book, by label. Optional; storefronts, metadata providers and
   * `metadataFiles` plugins only.
   */
  source_ids?: {
    /** Labels whose ids name an edition (`librivox`). */
    editions?: string[];
    /** Labels whose ids name a work. */
    works?: string[];
  };
  /**
   * `[acquire]` — how fast the host may download from one store account when
   * it starts the downloads itself. Optional, storefronts only.
   */
  acquire?: {
    /** Downloads per store account in any rolling 24 hours (1 to 10000). */
    downloads_per_day?: number;
    /** Seconds between two downloads on one store account (0 to 86400). */
    min_gap_seconds?: number;
    /** Seconds to pause after `rateLimited` without a retry time (1 to 604800). */
    cooldown_seconds?: number;
  };
  /**
   * `[[account_permissions]]` — outside services an account's owner may be
   * asked to allow. Optional, storefronts only.
   */
  account_permissions?: AccountPermissionToml[];
  /**
   * `[metadata]` — how a metadata provider's calls reach its service: the
   * account they act as and that account's daily budget. Optional,
   * metadata providers only.
   */
  metadata?: {
    /** `lookup`: calls carry the account the `type = "account"` setting names. */
    account?: string;
    /** Units the service allows one account per UTC day (1 to 10000000). */
    units_per_day?: number;
    /** Percent of the daily units the host spends on lookups (1 to 100, default 40). */
    daily_share_percent?: number;
    /** Units one call costs, per method (0 to 1000, default 1). */
    call_units?: Partial<Record<"lookup" | "search" | "chapters" | "editions", number>>;
  };
  /**
   * `[metadata_files]` — the metadata file dialects a `metadataFiles` plugin
   * implements. Required for that entrypoint, forbidden for others.
   */
  metadata_files?: {
    /** One row per dialect; never empty. */
    dialects?: MetadataFileDialectToml[];
  };
  /**
   * `[notifier]` — what a `notifier` plugin carries. Required for that
   * entrypoint, forbidden for others.
   */
  notifier?: NotifierToml;
  /** `[notifications]` — notification types raised through `env.NOTIFY`. */
  notifications?: {
    /** One row per type (`[[notifications.types]]`). */
    types?: NotificationTypeToml[];
  };
  /**
   * `[ingress]` — how an `ingress` plugin serves the library publicly.
   * Required for that entrypoint, forbidden for others.
   */
  ingress?: {
    /**
     * `relay`: the provider relays each request to the plugin, which hands it
     * to the library through `env.ORIGIN`. `direct`: the public address
     * points at the daemon; the plugin only keeps it current.
     */
    kind?: string;
  };
  /**
   * `[theme]` — where a theme package keeps its theme. Required with
   * `runtime = "data"`, forbidden otherwise.
   */
  theme?: {
    /** The theme document, a relative `.json` path in the package. */
    file?: string;
  };
  /**
   * `[provisioning]` — the guided setup a `provisioning` plugin offers.
   * Required for that entrypoint, forbidden for others.
   */
  provisioning?: {
    /** The provider the grant is for (`cloudflare`). */
    provider?: string;
    /** Grant kinds the plugin accepts (`api_token`); never empty. */
    grants?: string[];
    /** Where the operator creates a token at the provider (`https://`). */
    token_url?: string;
    /** The permissions a pasted token needs, one line each. */
    token_permissions?: string[];
    /** Non-secret setting keys the setup screen asks for before running. */
    inputs?: string[];
    /** Setting keys, secret or not, the plugin may write; never empty. */
    outputs?: string[];
    /** Whether the plugin can remove what it created. */
    deprovision?: boolean;
  };
  /**
   * `[observability]` — what an `observabilityDestination` plugin sends and
   * how it wants its batches. Required for that entrypoint, forbidden for
   * others.
   */
  observability?: {
    /** Signals the plugin sends (`logs`, `traces`, `metrics`); never empty. */
    signals?: string[];
    /** Batch body encoding: `otlp-json` (default) or `otlp-protobuf`. */
    encoding?: string;
    /** Default metrics temporality: `cumulative` (default) or `delta`. */
    temporality?: string;
    /** Buckets of the histograms it receives: `explicit` (default) or `exponential`. */
    histograms?: string;
    /** Largest batch body in bytes (65536 to 491520; default 491520). */
    max_batch_bytes?: number;
    /** Most records in one batch (1 to 100000; default 10000). */
    max_batch_records?: number;
    /** Largest single record in bytes (1024 to `max_batch_bytes`; default 262144). */
    max_record_bytes?: number;
    /** Longest a record waits before its batch is sent, in seconds (1 to 60; default 10). */
    flush_interval?: number;
    /**
     * Whether the plugin is a local store: it receives every signal whose
     * `persist` setting is on and answers observability queries. A store
     * binds at least one bucket and reaches no network.
     */
    store?: boolean;
  };
  /**
   * `[ai]` — model tasks the plugin serves on its `ai` entrypoint and the
   * tasks it calls through `env.AI`.
   */
  ai?: {
    /** Tasks the plugin's models perform; required with the `ai` entrypoint. */
    serves?: string[];
    /** Tasks the plugin runs through `env.AI`; declaring any asks for the binding. */
    calls?: string[];
  };
  /** Workerd isolate settings (required when `runtime = "workerd"`). */
  workerd?: {
    /** Cloudflare Workers compatibility date (`YYYY-MM-DD`) for the isolate. */
    compatibility_date: string;
    /**
     * Author compatibility flags. Only `python_workers` and
     * `disable_python_external_sdk`, and only together when the guest is Python.
     */
    compatibility_flags?: string[];
    /** Entrypoint module filename under `modules_dir` (for example `plugin.js`). */
    main_module: string;
    /** Modules directory relative to the plugin root (default `modules`). */
    modules_dir?: string;
    /** Named WorkerEntrypoint export on the main module (default `default`). */
    entrypoint?: string;
    /** Optional CPU / subrequest limits enforced by the host egress policy. */
    limits?: { cpu_ms?: number; subrequests?: number };
  };
  /**
   * Extra module descriptors. `path` is the source file. When `path` is
   * omitted or empty, `name` is the source in the modules directory.
   */
  modules?: Array<{ name: string; path?: string; type?: string }>;
  /** `[triggers]` — `jobs` command types for `job(controller)` and `crons` schedules for `scheduled(controller)`. */
  triggers?: { jobs?: string[]; crons?: string[] };
  /** `[events]` — consumer triggers and producer publish grants. */
  events?: {
    /** `[[events.consumers]]` rows delivered to `event(batch)`. */
    consumers?: EventConsumerToml[];
    /** `[[events.producers]]` rows the guest may publish through `EVENTS`. */
    producers?: EventProducerToml[];
  };
  /** `[bindings]` — what the plugin looks up and changes for patrons. */
  bindings?: BindingsToml;
  /** `[[databases]]` — plugin-owned database bindings on `env`. */
  databases?: Array<{ binding: string }>;
  /** `[vars]` — declares the `CONFIG` binding (values come from `[[settings]]`). */
  vars?: Record<string, unknown>;
  /** `[[settings]]` — operator settings schema validated and rendered by the host. */
  settings?: SettingToml[];
  /** `[secrets]` — sealed operator secrets binding (default name `SECRETS`). */
  secrets?: { binding?: string };
  /**
   * `[[kv_namespaces]]` — durable KV bindings (default name `KV`) served
   * from the library database; distinct from `databases`. `namespace`
   * defaults to the binding name lowercased.
   */
  kv_namespaces?: Array<{
    binding?: string;
    namespace?: string;
    max_value_bytes?: number;
    max_keys?: number;
  }>;
  /**
   * `[[buckets]]` — bucket bindings (R2-shaped `put`/`get`/`head`/`list`/
   * `delete`) over one prefix of a storage destination the operator picks.
   */
  buckets?: Array<{ binding?: string }>;
  /**
   * `[metrics]` — custom metrics: `[[metrics.datasets]]` bindings with
   * Workers Analytics Engine's `writeDataPoint`, aggregated into OTLP
   * metrics named `<dataset>.<double name>`.
   */
  metrics?: { datasets?: MetricsDatasetToml[] };
  /**
   * `[queues]` — Workers Queues: producers are `env` send bindings,
   * consumers are `queue(batch)` triggers on the host outbox.
   */
  queues?: QueuesToml;
  /**
   * `[link_codes]` — codes made in the web app that link an account
   * elsewhere to a patron, or connect something for the whole library.
   */
  link_codes?: LinkCodesToml;
  /** `[work_fs]`: native plugins only; refused with `runtime = "workerd"`. */
  work_fs?: { binding?: string };
  /**
   * `[oauth]` — browser sign-in (default name `OAUTH`): the host serves the
   * sign-in and forwards each request to `loginRequest`; no listener.
   */
  oauth?: { binding?: string };
  /**
   * `[sockets]` — host-brokered WebSockets (default name `SOCKETS`) that stay
   * open while the plugin sleeps; needs `capabilities.network.mode =
   * "outbound"`.
   */
  sockets?: { binding?: string };
  /** `[[webhooks]]` — inbound HTTP endpoints the host receives for the plugin. */
  webhooks?: WebhookToml[];
  /** How a storefront's store sign-ins may be shared (top-level `credentials`). */
  credentials?: "shareable" | "single_keeper";
  /** Network policy the operator must consent to. */
  capabilities: {
    /** Egress policy (`deny` / `outbound`, plus hostname domains for workerd). */
    network: {
      mode: string;
      domains?: string[];
      /** Native socket grants: one host and the ports it may be dialed on. */
      tcp?: Array<{ host: string; ports: number[] }>;
      /** Operator-style address grants (`10.0.0.0/8`, `fd00::/8`, one IP). */
      address_cidrs?: string[];
      /**
       * Hosts that receive the plugin's own `User-Agent` instead of the
       * host's `bookclerk/<version>` agent, with the reason the consent form
       * shows the operator.
       */
      own_user_agent?: { hosts: string[]; reason: string };
    };
    /**
     * Values the operator sets for this plugin as
     * `BOOKCLERK_PLUGIN_<ID>__<NAME>`, delivered as `env.HOST_ENV`.
     */
    host_env?: { names: string[]; reason: string };
    /** Host files or folders (`~/…`, `xdg-config/…` and the other named folders, or absolute), delivered as `env.HOST_FILES`. */
    host_files?: { paths: string[]; reason: string };
    /** Hosts beyond the network grant that serve the covers, pictures and samples the plugin's replies name. */
    media_hosts?: { hosts: string[]; reason: string };
    /** Asks for the node's graphics card; only a native plugin may. */
    gpu?: { reason: string };
  };
  /** Optional CLI schema block (`[[cli.commands]]`) mirrored into describe metadata. */
  cli?: unknown;
  /** Optional `[[oidc.clients]]` relying-party templates. */
  oidc?: { clients?: Array<Record<string, unknown>> };
};

/** One `[[account_permissions]]` row. */
export type AccountPermissionToml = {
  /** Key the plugin names in its errors (`[a-z][a-z0-9_]*`), unique within the plugin. */
  key: string;
  /** What the service is for, as one line for the account's owner (at most 120 characters). */
  title: string;
  /** What the service would be sent, as one line for the owner (at most 600 characters). */
  description: string;
};

/** One `[[webhooks]]` row. */
export type WebhookToml = {
  /** Endpoint name (`[a-z0-9][a-z0-9-]*`), unique within the plugin. */
  name: string;
  /** Largest accepted body in bytes (1 to 1 MiB; default 64 KiB). */
  max_body_bytes?: number;
  /** Requests accepted per minute for one instance (1 to 600; default 60). */
  rate_per_minute?: number;
  /** Seconds a stored delivery waits for the plugin (60 to 7 days; default 1 day). */
  retention_secs?: number;
  /** Lowercase request header names kept with each delivery. */
  headers?: string[];
  /** Whether the plugin answers the sender itself; nothing is stored. */
  respond?: boolean;
  /** Milliseconds a `respond` row's plugin has to answer (100 to 10000; default 2500). */
  response_timeout_ms?: number;
  /** How the host checks a request came from the sender. */
  signature: {
    /** `none`, `hmac-sha256` or `ed25519`, with that scheme's fields below. */
    scheme: string;
    /** Header carrying the signature (lowercase). */
    header?: string;
    /** Text before the signature in that header (at most 16 visible ASCII). */
    prefix?: string;
    /** `hex` (default) or `base64`. */
    encoding?: string;
    /** `hmac-sha256`: key of the `type = "secret"` setting holding the shared secret. */
    secret_setting?: string;
    /** `ed25519`: header whose decimal Unix seconds are signed ahead of the body. */
    timestamp_header?: string;
    /** `ed25519`: seconds that time may be from the host's clock (1 to 3600; default 300). */
    timestamp_tolerance_secs?: number;
    /** `ed25519`: key of the `type = "string"` setting holding the public key. */
    public_key_setting?: string;
  };
};

/** One `[[events.consumers]]` row. */
export type EventConsumerToml = {
  /** Versioned event type (`book_acquired`, …). */
  type: string;
  /** Schema versions the guest can consume (default `[1]`). */
  schema_versions?: number[];
  /** Whether the guest supports `suspended` results for this type. */
  supports_suspend?: boolean;
  /** Concurrency class copied onto deliveries (default `network`). */
  resource_class?: string;
  /** Optional host-owned payload filter (top-level key equality). */
  filter?: Record<string, unknown>;
  /** Redelivery attempts before dead-lettering. */
  max_retries?: number;
  /** Seconds a due delivery may wait before the host expires it (60..=1209600). */
  message_retention_period?: number;
  /** True when the plugin cannot run without this event; needs a `reason`. */
  required?: boolean;
  /**
   * Asks to learn who the event is about (the patron, the store account or
   * the holder). Without it the host leaves those fields out.
   */
  identity?: IdentityRequestToml;
  /** Why the plugin wants the event, shown on the consent screen (one line). */
  reason?: string;
  /** Plugin keys to accept the event from; only for events plugins publish. */
  from?: string[];
};

/** The `identity` table of an `[[events.consumers]]` row. */
export type IdentityRequestToml = {
  /** True when the plugin cannot run without knowing who; needs a `reason`. */
  required?: boolean;
  /** Why the plugin wants to know who, shown on the consent screen (one line). */
  reason?: string;
};

/** What a `[bindings]` row does: look something up, or change it. */
export type BindingAccessToml = "read" | "write";

/** One `[bindings]` row for a part whose answers name nobody, or always do. */
export type BindingRowToml = {
  /** `read` looks the part up, `write` changes it. */
  access: BindingAccessToml[];
  /** True when the plugin cannot run without all of `access`; needs a `reason`. */
  required?: boolean;
  /** Why the plugin asks, shown on the consent screen (one line). */
  reason?: string;
};

/** One `[bindings]` row for a part that can also say who an entry is about. */
export type IdentityBindingRowToml = BindingRowToml & {
  /** Asks to learn who each looked-up entry is about; needs `read`. */
  identity?: IdentityRequestToml;
};

/** `[bindings]`: the parts of the bindings the plugin calls, one row each. */
export type BindingsToml = {
  /** The library's books, through `env.LIBRARY`. */
  library?: {
    /** The books and their details; `read` only. */
    books?: BindingRowToml;
    /** Downloads: `read` lists them, `write` asks for one. */
    downloads?: BindingRowToml;
    /** Which accounts, branches and patrons have a book; `read` only. */
    holdings?: IdentityBindingRowToml;
    /** What the stored audio sounds like; `read` only. */
    fingerprints?: BindingRowToml;
    /** What the stores say about the editions held; `read` only. */
    listings?: BindingRowToml;
  };
  /** What patrons do with books, through `env.ACTIVITY`. */
  activity?: {
    /** Wishes. */
    wishlist?: IdentityBindingRowToml;
    /** Followed series and people. */
    follows?: IdentityBindingRowToml;
    /** Progress and reading status. */
    progress?: IdentityBindingRowToml;
    /** Ratings. */
    ratings?: IdentityBindingRowToml;
    /** Reviews. */
    reviews?: IdentityBindingRowToml;
  };
  /** What the stores have and the library recommends, through `env.DISCOVER`. */
  discover?: {
    /** Books in the connected stores; `read` only. */
    search?: BindingRowToml;
    /** What the library recommends to each patron; `read` only. */
    shelves?: BindingRowToml;
    /** How well books go with each patron's taste; `read` only. */
    matches?: BindingRowToml;
  };
  /**
   * Who the patrons are, through `env.PATRONS`: `read` lists them by name,
   * `write` links outside accounts to them.
   */
  patrons?: BindingRowToml;
};

/** What the rows of one part of a binding may ask for. */
type BindingPart = {
  /** Consent area, which also names the row: `bindings.<area>`. */
  area: string;
  /** Whether the row may list `write`. */
  writable: boolean;
  /** Whether the row may have an `identity` table. */
  identity: boolean;
};

/** Every row `[bindings]` can have, in the order the consent screen shows them. */
export const BINDING_PARTS: readonly BindingPart[] = [
  { area: "library.books", writable: false, identity: false },
  { area: "library.downloads", writable: true, identity: false },
  { area: "library.holdings", writable: false, identity: true },
  { area: "library.fingerprints", writable: false, identity: false },
  { area: "library.listings", writable: false, identity: false },
  { area: "activity.wishlist", writable: true, identity: true },
  { area: "activity.follows", writable: true, identity: true },
  { area: "activity.progress", writable: true, identity: true },
  { area: "activity.ratings", writable: true, identity: true },
  { area: "activity.reviews", writable: true, identity: true },
  { area: "discover.search", writable: false, identity: false },
  { area: "discover.shelves", writable: false, identity: false },
  { area: "discover.matches", writable: false, identity: false },
  { area: "patrons", writable: true, identity: false },
];

/** The bindings whose rows are split into parts. */
export const SPLIT_BINDINGS = ["library", "activity", "discover"] as const;

/**
 * The `[bindings]` rows of a validated manifest.
 *
 * @param m - A validated manifest.
 * @returns Each row there is with its area, in the order of
 *   {@link BINDING_PARTS}.
 */
export function bindingRows(m: Manifest): Array<{ area: string; row: IdentityBindingRowToml }> {
  const tables: Record<string, unknown> = { ...m.bindings };
  return BINDING_PARTS.flatMap(({ area }) => {
    const [binding = "", part] = area.split(".");
    const table = tables[binding] as Record<string, unknown> | undefined;
    const row = part === undefined ? table : table?.[part];
    return row === undefined ? [] : [{ area, row: row as IdentityBindingRowToml }];
  });
}

/** One `[[events.producers]]` row. */
export type EventProducerToml = {
  /** Event type the plugin publishes (snake_case, not one of the host's). */
  type: string;
  /** Publisher binding name on `env` (default `EVENTS`). */
  binding?: string;
  /** True when the plugin cannot run without publishing it; needs a `reason`. */
  required?: boolean;
  /** Why the plugin publishes the event, shown on the consent screen (one line). */
  reason?: string;
};

/** `[link_codes]`: the link codes the plugin takes, at least one kind. */
export interface LinkCodesToml {
  /** The plugin's queue the host announces each code on, as a JSON `LinkCodeMade`. */
  queue: string;
  /** Codes that link a patron's account elsewhere to them. */
  patron?: LinkCodeKindToml;
  /** Codes an Administrator makes, that connect something for everyone. */
  library?: LinkCodeKindToml;
}

/** What the web app says about one kind of link code. */
export interface LinkCodeKindToml {
  /** What is linked, such as `Discord`: one line of at most 40 characters. */
  name: string;
  /** Where to type the code: one line of at most 200 characters. */
  hint: string;
}

/** `[queues]` producers and consumers. */
export type QueuesToml = {
  /** `[[queues.producers]]` rows: queue plus the `env` binding that sends to it. */
  producers?: QueueProducerToml[];
  /** `[[queues.consumers]]` rows delivered to `queue(batch)`. */
  consumers?: QueueConsumerToml[];
};

/** One `[[queues.producers]]` row. */
export type QueueProducerToml = {
  /** Queue name (`[a-z0-9][a-z0-9._-]*`; `core.` and `node.` are reserved). */
  queue: string;
  /** Binding name on `env` (`[A-Z][A-Z0-9_]*`); required. */
  binding: string;
};

/** One `[[queues.consumers]]` row. */
export type QueueConsumerToml = {
  /** Queue name to consume. */
  queue: string;
  /** Most messages per `queue(batch)` call (default 10, at most 100). */
  max_batch_size?: number;
  /** Longest wait in seconds to fill a batch (default 5, at most 60). */
  max_batch_timeout?: number;
  /** Redeliveries before dead-lettering (default 3, at most 100). */
  max_retries?: number;
  /** Queue that receives messages once `max_retries` is exhausted. */
  dead_letter_queue?: string;
  /** Seconds a retried message waits before redelivery (default 0, at most 43200). */
  retry_delay?: number;
  /** Most concurrent `queue(batch)` invocations; omitted lets the host choose. */
  max_concurrency?: number;
  /** Seconds a due message may wait before the host expires it (60..=1209600). */
  message_retention_period?: number;
};

/** Shortest `message_retention_period` in seconds, as in Cloudflare Queues. */
export const MIN_MESSAGE_RETENTION_SECS = 60;
/** Longest `message_retention_period` in seconds (14 days), as in Cloudflare Queues. */
export const MAX_MESSAGE_RETENTION_SECS = 1_209_600;

/**
 * Checks a consumer's optional `message_retention_period`.
 *
 * @param field - The consumer row, such as `events.consumers[0]`, for the error.
 * @param secs - The declared retention in seconds; omitted passes.
 * @throws {Error} When `secs` is not an integer inside the allowed range.
 */
function validateMessageRetention(field: string, secs: number | undefined): void {
  if (secs == null) return;
  if (
    !Number.isInteger(secs) ||
    secs < MIN_MESSAGE_RETENTION_SECS ||
    secs > MAX_MESSAGE_RETENTION_SECS
  ) {
    throw new Error(
      `plugin.toml: ${field}.message_retention_period must be ${MIN_MESSAGE_RETENTION_SECS}..=${MAX_MESSAGE_RETENTION_SECS} seconds`,
    );
  }
}

/** Longest queue name. */
export const MAX_QUEUE_NAME_LEN = 63;
/** Queue-name prefixes only the host may use. */
export const RESERVED_QUEUE_PREFIXES = ["core.", "node."] as const;

/**
 * True when `name` is a valid queue name: `[a-z0-9][a-z0-9._-]*`, at most
 * {@link MAX_QUEUE_NAME_LEN} characters.
 *
 * @param name - Candidate queue name.
 * @returns Whether the grammar accepts it.
 */
export function isValidQueueName(name: string): boolean {
  return (
    name.length > 0 && name.length <= MAX_QUEUE_NAME_LEN && /^[a-z0-9][a-z0-9._-]*$/.test(name)
  );
}

function validateQueueName(field: string, name: unknown): void {
  const text = typeof name === "string" ? name : "";
  if (!isValidQueueName(text)) {
    throw new Error(
      `plugin.toml: ${field} \`${text}\` must be \`[a-z0-9][a-z0-9._-]*\` and at most ${MAX_QUEUE_NAME_LEN} chars`,
    );
  }
  if (RESERVED_QUEUE_PREFIXES.some((prefix) => text.startsWith(prefix))) {
    throw new Error(
      `plugin.toml: ${field} \`${text}\` uses a host-reserved prefix (\`core.\`, \`node.\`)`,
    );
  }
}

/**
 * Domain event types only the host emits, one fact each: an edition's acquire
 * state (`book_*`), the library model (`edition_*`, `holding_*`), an upload or
 * storage intake batch (`ingest_batch_finished`), a patron's wishlist and
 * follows (`wishlist_*`, `follow_*`), how far they got in a book
 * (`progress_*`), and their shelf, ratings and reviews
 * (`reading_status_changed`, `rating_*`, `review_*`). Plugins consume them but
 * cannot declare them under `[[events.producers]]`.
 */
export const HOST_EVENT_TYPES: ReadonlySet<string> = new Set([
  "book_queued",
  "book_download_started",
  "book_acquired",
  "book_acquire_failed",
  "book_acquire_reset",
  "edition_linked",
  "edition_updated",
  "holding_added",
  "holding_removed",
  "holding_access_ended",
  "holding_access_restored",
  "ingest_batch_finished",
  "wishlist_added",
  "wishlist_updated",
  "wishlist_removed",
  "follow_added",
  "follow_updated",
  "follow_removed",
  "progress_started",
  "progress_updated",
  "progress_finished",
  "progress_synced",
  "reading_status_changed",
  "rating_saved",
  "rating_removed",
  "review_saved",
  "review_removed",
]);

/** Event type grammar: snake_case `[a-z][a-z0-9_]*`, as the host checks it. */
const EVENT_TYPE_RE = /^[a-z][a-z0-9_]*$/;

/** Largest `max_value_bytes` a `[[kv_namespaces]]` row may declare (1 MiB). */
export const MAX_KV_NAMESPACE_VALUE_BYTES = 1_048_576;
/** Largest `max_keys` a `[[kv_namespaces]]` row may declare. */
export const MAX_KV_NAMESPACE_KEYS = 1_000_000;

function validateKvNamespaces(m: Manifest): void {
  for (const [i, row] of (m.kv_namespaces ?? []).entries()) {
    const namespace = row.namespace ?? String(row.binding || "KV").toLowerCase();
    if (!isValidQueueName(namespace)) {
      throw new Error(
        `plugin.toml: kv_namespaces[${i}].namespace \`${namespace}\` must be \`[a-z0-9][a-z0-9._-]*\` and at most ${MAX_QUEUE_NAME_LEN} chars`,
      );
    }
    const maxValue = row.max_value_bytes ?? 65_536;
    if (!Number.isInteger(maxValue) || maxValue < 1 || maxValue > MAX_KV_NAMESPACE_VALUE_BYTES) {
      throw new Error(
        `plugin.toml: kv_namespaces[${i}].max_value_bytes must be 1..=${MAX_KV_NAMESPACE_VALUE_BYTES}`,
      );
    }
    const maxKeys = row.max_keys ?? 10_000;
    if (!Number.isInteger(maxKeys) || maxKeys < 1 || maxKeys > MAX_KV_NAMESPACE_KEYS) {
      throw new Error(
        `plugin.toml: kv_namespaces[${i}].max_keys must be 1..=${MAX_KV_NAMESPACE_KEYS}`,
      );
    }
  }
}

function validateQueues(m: Manifest): void {
  for (const [i, producer] of (m.queues?.producers ?? []).entries()) {
    validateQueueName(`queues.producers[${i}].queue`, producer.queue);
    if (!producer.binding || !String(producer.binding).trim()) {
      throw new Error(`plugin.toml: queues.producers[${i}].binding is required`);
    }
  }
  const seen = new Set<string>();
  for (const [i, consumer] of (m.queues?.consumers ?? []).entries()) {
    validateQueueName(`queues.consumers[${i}].queue`, consumer.queue);
    if (seen.has(consumer.queue)) {
      throw new Error(
        `plugin.toml: queues.consumers[${i}].queue \`${consumer.queue}\` is duplicated`,
      );
    }
    seen.add(consumer.queue);
    const batch = consumer.max_batch_size ?? 10;
    if (!Number.isInteger(batch) || batch < 1 || batch > 100) {
      throw new Error(`plugin.toml: queues.consumers[${i}].max_batch_size must be 1..=100`);
    }
    const timeout = consumer.max_batch_timeout ?? 5;
    if (!Number.isInteger(timeout) || timeout < 0 || timeout > 60) {
      throw new Error(
        `plugin.toml: queues.consumers[${i}].max_batch_timeout must be at most 60 seconds`,
      );
    }
    const retries = consumer.max_retries ?? 3;
    if (!Number.isInteger(retries) || retries < 0 || retries > 100) {
      throw new Error(`plugin.toml: queues.consumers[${i}].max_retries must be at most 100`);
    }
    const delay = consumer.retry_delay ?? 0;
    if (!Number.isInteger(delay) || delay < 0 || delay > 43200) {
      throw new Error(
        `plugin.toml: queues.consumers[${i}].retry_delay must be at most 43200 seconds`,
      );
    }
    if (
      consumer.max_concurrency != null &&
      (!Number.isInteger(consumer.max_concurrency) || consumer.max_concurrency < 1)
    ) {
      throw new Error(`plugin.toml: queues.consumers[${i}].max_concurrency must be at least 1`);
    }
    validateMessageRetention(`queues.consumers[${i}]`, consumer.message_retention_period);
    if (consumer.dead_letter_queue != null) {
      validateQueueName(`queues.consumers[${i}].dead_letter_queue`, consumer.dead_letter_queue);
      if (consumer.dead_letter_queue === consumer.queue) {
        throw new Error(
          `plugin.toml: queues.consumers[${i}].dead_letter_queue must differ from the consumed queue`,
        );
      }
    }
  }
}

/** Value types accepted in `[[settings]] type`. */
export const SETTING_TYPES = [
  "string",
  "bool",
  "integer",
  "enum",
  "secret",
  "table",
  "account",
] as const;

/** Value types a `[[settings.columns]]` entry of a `table` setting may have. */
export const COLUMN_TYPES = ["string", "bool", "integer", "enum"] as const;

/** Most columns one `table` setting may declare. */
const MAX_TABLE_COLUMNS = 16;

/** Most rows one `table` value may hold. */
const MAX_TABLE_ROWS = 64;

/** One cell of a `table` setting row. */
export type SettingCellToml = string | number | boolean;

/** One `[[settings.columns]]` entry: a record field every row of a `table` setting has. */
export type SettingColumnToml = {
  /** Field name (`^[a-z][a-z0-9_]{0,63}$`), unique within the table. */
  key: string;
  /** Column heading; defaults to the key. */
  label?: string;
  /** Value type of the cells. */
  type: (typeof COLUMN_TYPES)[number];
  /** Allowed values for `type = "enum"`. */
  values?: Array<{ id: string; label?: string }>;
  /** Value a row takes when it leaves the column out. */
  default?: SettingCellToml;
  /** When true, every row must have a value (from the row or `default`). */
  required?: boolean;
  /** Optional help text. */
  description?: string;
};

/** One `[[settings]]` row: an operator setting the host validates and renders. */
export type SettingToml = {
  /** Setting key (`^[a-z][a-z0-9_]{0,63}$`), unique within the plugin. */
  key: string;
  /** Operator-facing label; defaults to the key. */
  label?: string;
  /** Value type; `secret` values arrive in `SECRETS`, never in `CONFIG`. */
  type: (typeof SETTING_TYPES)[number];
  /** Allowed values for `type = "enum"`. */
  values?: Array<{ id: string; label?: string }>;
  /**
   * Default applied when the instance document omits the key (not for
   * secrets); an array of row tables for `type = "table"`.
   */
  default?: SettingCellToml | Array<Record<string, SettingCellToml>>;
  /** When true, a spawn without a value fails. */
  required?: boolean;
  /** Optional help text. */
  description?: string;
  /** Columns of a `type = "table"` setting, in display order. */
  columns?: SettingColumnToml[];
  /**
   * Network grant the value names once the operator approves it (`fetch` or
   * `tcp`); only a `string` setting may declare it.
   */
  network?: (typeof SETTING_NETWORKS)[number];
  /** Port a value without one uses (1-65535); needs `network`. */
  default_port?: number;
  /**
   * When true, the library makes this secret itself (32 random bytes in
   * base64url) and nobody can set or read it.
   */
  generated?: boolean;
};

/** Most `values` one enum entry may declare. */
const MAX_SETTING_VALUES = 64;

/** Longest string value (and enum id) a setting may hold, in UTF-8 bytes. */
const MAX_SETTING_STRING_BYTES = 1024;

/** Network grant kinds a string setting may declare (`network`). */
const SETTING_NETWORKS = ["fetch", "tcp"] as const;

/** One entry the settings checks read: a `[[settings]]` row or a table column. */
type SettingEntry = {
  /** Setting or column key. */
  key?: unknown;
  /** Declared value type. */
  type?: unknown;
  /** Allowed values of an enum. */
  values?: Array<{ id?: unknown }>;
  /** Declared default. */
  default?: unknown;
  /** Whether a value is required. */
  required?: unknown;
  /** Columns of a table setting. */
  columns?: SettingEntry[];
  /** Network grant kind of a string setting. */
  network?: unknown;
  /** Port the network grant uses when the value names none. */
  default_port?: unknown;
  /** Whether the library makes the value. */
  generated?: unknown;
};

/**
 * UTF-8 length of `text` in bytes.
 *
 * @param text - Value.
 * @returns Byte count.
 */
function utf8Length(text: string): number {
  return new TextEncoder().encode(text).length;
}

/**
 * Checks an entry's `values` the way the host's `validate_values` does.
 *
 * @param entry - Setting or column.
 * @returns The first failed rule, or `null`.
 */
function settingValuesError(entry: SettingEntry): string | null {
  const key = String(entry.key ?? "");
  const values = entry.values ?? [];
  if (entry.type === "enum") {
    if (values.length === 0) return `enum setting \`${key}\` must declare \`values\``;
    if (values.length > MAX_SETTING_VALUES) {
      return `enum setting \`${key}\` declares more than ${MAX_SETTING_VALUES} values`;
    }
    const ids = new Set<string>();
    for (const value of values) {
      const id = typeof value.id === "string" ? value.id : "";
      if (!id || utf8Length(id) > MAX_SETTING_STRING_BYTES) {
        return `enum setting \`${key}\` has an invalid value id`;
      }
      if (ids.has(id)) return `enum setting \`${key}\` value \`${id}\` is duplicated`;
      ids.add(id);
    }
  } else if (values.length > 0) {
    return `setting \`${key}\` declares \`values\` but is not an enum`;
  }
  return null;
}

/**
 * Checks one value against an entry the way the host's `check_value` does.
 *
 * @param entry - Setting or column.
 * @param value - Candidate value.
 * @returns The first failed rule, or `null`.
 */
function settingValueError(entry: SettingEntry, value: unknown): string | null {
  const key = String(entry.key ?? "");
  switch (entry.type) {
    case "secret":
      return `setting \`${key}\` is a secret; store it through the secrets binding`;
    case "bool":
      return typeof value === "boolean" ? null : `setting \`${key}\` must be a boolean`;
    case "integer":
      // The host stores an integer setting as a signed 64-bit value.
      return (typeof value === "number" &&
        Number.isInteger(value) &&
        value >= -(2 ** 63) &&
        value < 2 ** 63) ||
        (typeof value === "bigint" && value >= -(2n ** 63n) && value < 2n ** 63n)
        ? null
        : `setting \`${key}\` must be an integer`;
    case "enum": {
      const ids = (entry.values ?? []).map((v) => String(v.id ?? ""));
      return typeof value === "string" && ids.includes(value)
        ? null
        : `setting \`${key}\` must be one of: ${ids.join(", ")}`;
    }
    case "table":
      return settingRowsError(entry, value);
    case "account":
      // An account id; empty means no account is chosen.
      if (typeof value !== "string") return `setting \`${key}\` must be an account id string`;
      return utf8Length(value) <= MAX_SETTING_STRING_BYTES && !/\p{Cc}/u.test(value)
        ? null
        : `setting \`${key}\` must name an account (at most ${MAX_SETTING_STRING_BYTES} bytes, no control characters)`;
    default:
      if (typeof value !== "string") return `setting \`${key}\` must be a string`;
      return utf8Length(value) <= MAX_SETTING_STRING_BYTES && !value.includes("\0")
        ? null
        : `setting \`${key}\` must be at most ${MAX_SETTING_STRING_BYTES} bytes`;
  }
}

/**
 * Checks a table value's rows the way the host's `check_rows` does.
 *
 * @param entry - Table setting.
 * @param value - Candidate rows.
 * @returns The first failed rule, or `null`.
 */
function settingRowsError(entry: SettingEntry, value: unknown): string | null {
  const key = String(entry.key ?? "");
  if (!Array.isArray(value)) return `setting \`${key}\` must be an array of rows`;
  if (value.length > MAX_TABLE_ROWS) {
    return `setting \`${key}\` may hold at most ${MAX_TABLE_ROWS} rows`;
  }
  const columns = entry.columns ?? [];
  for (const [index, row] of value.entries()) {
    const number = index + 1;
    if (!isPlainTable(row)) {
      return `setting \`${key}\` row ${number} must be an object`;
    }
    const fields = row as Record<string, unknown>;
    // The host reads rows as sorted JSON objects.
    for (const field of Object.keys(fields).sort()) {
      const column = columns.find((c) => c.key === field);
      if (!column) return `setting \`${key}\` row ${number}: column \`${field}\` is not declared`;
      const err = settingValueError(column, fields[field]);
      if (err) return `setting \`${key}\` row ${number}: ${err}`;
    }
    for (const column of columns) {
      const name = String(column.key ?? "");
      if (
        column.required === true &&
        column.default === undefined &&
        !Object.hasOwn(fields, name)
      ) {
        return `setting \`${key}\` row ${number}: column \`${name}\` is required`;
      }
    }
  }
  return null;
}

/**
 * Whether a parsed TOML value is a table: a plain object, not an array, a
 * date or another class instance.
 *
 * @param value - Parsed value.
 * @returns `true` for a table.
 */
function isPlainTable(value: unknown): value is Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

/**
 * Checks a setting's columns the way the host's `validate_columns` does.
 *
 * @param entry - Setting.
 * @returns The first failed rule, or `null`.
 */
function settingColumnsError(entry: SettingEntry): string | null {
  const key = String(entry.key ?? "");
  const raw: unknown = entry.columns;
  if (raw != null && !Array.isArray(raw)) {
    return `setting \`${key}\` \`columns\` must be an array of tables`;
  }
  const columns = entry.columns ?? [];
  if (entry.type !== "table") {
    return columns.length === 0
      ? null
      : `setting \`${key}\` declares \`columns\` but is not a table`;
  }
  if (columns.length === 0) return `table setting \`${key}\` must declare \`columns\``;
  if (columns.length > MAX_TABLE_COLUMNS) {
    return `table setting \`${key}\` declares more than ${MAX_TABLE_COLUMNS} columns`;
  }
  const seen = new Set<string>();
  for (const column of columns) {
    const name = String(column.key ?? "");
    const where = `table setting \`${key}\` column \`${name}\``;
    if (!SETTING_KEY_RE.test(name)) return `${where} must match ^[a-z][a-z0-9_]{0,63}$`;
    if (seen.has(name)) return `${where} is duplicated`;
    seen.add(name);
    if (!(COLUMN_TYPES as readonly string[]).includes(String(column.type))) {
      return `${where} must be a string, bool, integer or enum`;
    }
    if ((column.columns ?? []).length > 0) return `${where} may not declare columns`;
    if (column.network !== undefined || column.default_port !== undefined) {
      return `${where} may not declare \`network\` or \`default_port\``;
    }
    if (column.generated === true) return `${where} may not be \`generated\``;
    const valuesErr = settingValuesError(column);
    if (valuesErr) return `table setting \`${key}\`: ${valuesErr}`;
    if (column.default !== undefined) {
      const err = settingValueError(column, column.default);
      if (err) return `table setting \`${key}\` column default: ${err}`;
    }
  }
  return null;
}

/**
 * Checks a setting's network grant the way the host's `validate_network` does.
 *
 * @param entry - Setting.
 * @returns The first failed rule, or `null`.
 */
function settingNetworkError(entry: SettingEntry): string | null {
  const key = String(entry.key ?? "");
  if (entry.network === undefined) {
    return entry.default_port === undefined
      ? null
      : `setting \`${key}\` declares \`default_port\` without \`network\``;
  }
  if (!(SETTING_NETWORKS as readonly unknown[]).includes(entry.network)) {
    return `setting \`${key}\` network must be one of ${SETTING_NETWORKS.join(", ")}`;
  }
  if (entry.type !== "string") return `setting \`${key}\` declares \`network\` but is not a string`;
  const port = entry.default_port;
  if (
    port !== undefined &&
    (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65535)
  ) {
    return `setting \`${key}\` \`default_port\` must be 1-65535`;
  }
  return null;
}

/**
 * Checks `generated` the way the host's `validate_generated` does.
 *
 * @param entry - Setting.
 * @returns The first failed rule, or `null`.
 */
function settingGeneratedError(entry: SettingEntry): string | null {
  const key = String(entry.key ?? "");
  if (entry.generated !== true) return null;
  if (entry.type !== "secret") {
    return `setting \`${key}\` declares \`generated\` but is not a secret`;
  }
  return entry.required === true
    ? `setting \`${key}\` is \`generated\`, so it may not be \`required\``
    : null;
}

/** Setting key and column key grammar (host `is_valid_setting_key`). */
const SETTING_KEY_RE = /^[a-z][a-z0-9_]{0,63}$/;

/**
 * Validates `[[settings]]` the way the host's settings schema does, in its
 * order and with its messages.
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a key, type, value list, column, network grant or
 *   default is invalid, or the binding a value travels in is missing.
 */
function validateSettings(m: Manifest): void {
  const settings = (m.settings ?? []) as SettingEntry[];
  const fail = (message: string): never => {
    throw new Error(`plugin.toml: [[settings]] ${message}`);
  };
  if (settings.length > 32) fail("at most 32 settings may be declared");
  const seen = new Set<string>();
  let accountSetting: string | null = null;
  for (const spec of settings) {
    const key = String(spec.key ?? "");
    if (!SETTING_KEY_RE.test(key))
      fail(`settings key \`${key}\` must match ^[a-z][a-z0-9_]{0,63}$`);
    if (seen.has(key)) fail(`settings key \`${key}\` is duplicated`);
    seen.add(key);
    if (!(SETTING_TYPES as readonly string[]).includes(String(spec.type))) {
      fail(`setting \`${key}\` type must be one of ${SETTING_TYPES.join(", ")}`);
    }
    const shapeErr =
      settingValuesError(spec) ??
      settingColumnsError(spec) ??
      settingNetworkError(spec) ??
      settingGeneratedError(spec);
    if (shapeErr) fail(shapeErr);
    if (spec.type === "account") {
      if (accountSetting !== null) {
        fail(`account setting \`${key}\` duplicates \`${accountSetting}\`: declare at most one`);
      }
      accountSetting = key;
      if (spec.default !== undefined) fail(`account setting \`${key}\` may not declare a default`);
    }
    if (spec.type === "secret") {
      if (spec.default !== undefined) fail(`secret setting \`${key}\` may not declare a default`);
      if (!m.secrets) fail(`secret setting \`${key}\` requires the \`[secrets]\` binding`);
      continue;
    }
    if (!isPlainTable(m.vars)) fail(`setting \`${key}\` requires the \`[vars]\` binding`);
    if (spec.default !== undefined) {
      const err = settingValueError(spec, spec.default);
      if (err) fail(`default for ${err}`);
    }
  }
}

/** One `[[metadata_files.dialects]]` row. */
export type MetadataFileDialectToml = {
  /** Dialect id (`[a-z][a-z0-9_]{0,63}`), unique within the plugin. */
  id?: string;
  /** Name shown in settings and on a book's files list. */
  name?: string;
  /** Exact file names the dialect reads, compared without ASCII case. */
  file_names?: string[];
  /** File name endings (each starting with `.`), compared without ASCII case. */
  suffixes?: string[];
  /** Fields the format carries (wire names such as `title`, `publishedAt`). */
  fields?: string[];
  /** Credit roles the format carries; required exactly when `fields` names `credits`. */
  credit_roles?: string[];
  /** Whether the dialect also writes files. */
  writes?: boolean;
};

/** Fields a `[[metadata_files.dialects]].fields` entry may name. */
const METADATA_FIELDS = [
  "title",
  "subtitle",
  "description",
  "publisher",
  "publishedAt",
  "language",
  "genres",
  "tags",
  "abridgement",
  "expressionKind",
  "identifiers",
  "credits",
  "series",
  "chapters",
  "duration",
  "explicitness",
];

/** Credit roles a `[[metadata_files.dialects]].credit_roles` entry may name. */
const CREDIT_ROLES = [
  "author",
  "narrator",
  "translator",
  "editor",
  "illustrator",
  "publisher",
  "host",
  "cast",
  "adaptor",
];

/** Dialect id grammar, as the host's `is_dialect_id`. */
const DIALECT_ID = /^[a-z][a-z0-9_]{0,63}$/;

/**
 * True when `name` is printable ASCII naming one file with no folder, as the
 * host's `is_ascii_file_name`.
 *
 * @param name - File name or suffix as written in `plugin.toml`.
 * @returns Whether the host would accept it.
 */
function isAsciiFileName(name: string): boolean {
  return (
    /^[\x20-\x7e]+$/.test(name) &&
    name.length <= 255 &&
    name !== "." &&
    name !== ".." &&
    !name.includes("/") &&
    !name.includes("\\")
  );
}

/**
 * Checks `[ingress]` against the entrypoints, with the host's rules and
 * messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When an `ingress` plugin has no table, another plugin has
 *   one, or the table has an unknown key or a `kind` other than `relay` or
 *   `direct`.
 */
function validateIngress(m: Manifest): void {
  const exported = ((m.entrypoints ?? []) as readonly string[]).includes("ingress");
  const table = m.ingress;
  if (table == null) {
    if (exported) {
      throw new Error(
        'plugin.toml: `[ingress]` is required for a plugin with the `ingress` entrypoint (set `kind` to "relay" or "direct")',
      );
    }
    return;
  }
  if (!exported) {
    throw new Error("plugin.toml: `[ingress]` needs the `ingress` entrypoint");
  }
  for (const key of Object.keys(table)) {
    if (key !== "kind") throw new Error(`plugin.toml: \`[ingress]\` has unknown key \`${key}\``);
  }
  if (table.kind !== "relay" && table.kind !== "direct") {
    throw new Error('plugin.toml: `[ingress].kind` must be "relay" or "direct"');
  }
}

/** Keys an `[observability]` table may carry. */
const OBSERVABILITY_KEYS = new Set([
  "signals",
  "encoding",
  "temporality",
  "histograms",
  "max_batch_bytes",
  "max_batch_records",
  "max_record_bytes",
  "flush_interval",
  "store",
]);

/** Signals an `[observability]` table may list. */
const OBSERVABILITY_SIGNALS = new Set(["logs", "traces", "metrics", "data_points", "tail"]);

/** Largest observability batch body, in bytes (the ABI cap). */
const MAX_OBSERVABILITY_BATCH_BYTES = 491520;

/**
 * Reads an optional whole-number `[observability]` key.
 *
 * @param table - The `[observability]` table.
 * @param key - Key to read.
 * @param fallback - Value when the key is absent.
 * @returns The value, or `fallback`.
 * @throws {Error} When the value is not a whole number.
 */
function observabilityNumber(
  table: Record<string, unknown>,
  key: string,
  fallback: number,
): number {
  const value = table[key];
  if (value == null) {
    return fallback;
  }
  if (typeof value !== "number" || !Number.isInteger(value)) {
    throw new Error(`plugin.toml: \`[observability].${key}\` must be a whole number`);
  }
  return value;
}

/**
 * Checks `[observability]` against the entrypoints and keeps an
 * observability destination to that one job, with the host's rules and
 * messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When an `observabilityDestination` plugin has no table or
 *   another plugin has one, a value is out of range, or the plugin does any
 *   other work.
 */
function validateObservability(m: Manifest): void {
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  const exported = entrypoints.includes("observabilityDestination");
  const table = m.observability as Record<string, unknown> | undefined;
  if (table == null) {
    if (exported) {
      throw new Error(
        "plugin.toml: `[observability]` is required for a plugin with the `observabilityDestination` entrypoint",
      );
    }
    return;
  }
  if (!exported) {
    throw new Error(
      "plugin.toml: `[observability]` needs the `observabilityDestination` entrypoint",
    );
  }
  for (const key of Object.keys(table)) {
    if (!OBSERVABILITY_KEYS.has(key)) {
      throw new Error(`plugin.toml: \`[observability]\` has unknown key \`${key}\``);
    }
  }
  const signals = table.signals;
  if (!Array.isArray(signals) || !signals.every((s) => OBSERVABILITY_SIGNALS.has(String(s)))) {
    throw new Error(
      "plugin.toml: `[observability].signals` must list `logs`, `traces`, `metrics`, `data_points` or `tail`",
    );
  }
  if (signals.length === 0) {
    throw new Error("plugin.toml: `[observability].signals` is empty");
  }
  if (new Set(signals).size !== signals.length) {
    throw new Error("plugin.toml: `[observability].signals` names a signal twice");
  }
  if (
    table.encoding != null &&
    table.encoding !== "otlp-json" &&
    table.encoding !== "otlp-protobuf" &&
    table.encoding !== "records"
  ) {
    throw new Error(
      'plugin.toml: `[observability].encoding` must be "otlp-json", "otlp-protobuf" or "records"',
    );
  }
  if (
    table.encoding === "records" &&
    (table.store === true || signals.length !== 1 || signals[0] !== "logs")
  ) {
    throw new Error('plugin.toml: `encoding = "records"` carries only `logs`, and not to a store');
  }
  if (
    table.temporality != null &&
    table.temporality !== "cumulative" &&
    table.temporality !== "delta"
  ) {
    throw new Error('plugin.toml: `[observability].temporality` must be "cumulative" or "delta"');
  }
  if (
    table.histograms != null &&
    table.histograms !== "explicit" &&
    table.histograms !== "exponential"
  ) {
    throw new Error(
      'plugin.toml: `[observability].histograms` must be "explicit" or "exponential"',
    );
  }
  const batchBytes = observabilityNumber(table, "max_batch_bytes", MAX_OBSERVABILITY_BATCH_BYTES);
  if (batchBytes < 65536 || batchBytes > MAX_OBSERVABILITY_BATCH_BYTES) {
    throw new Error(
      `plugin.toml: \`[observability].max_batch_bytes\` must be 65536..=${MAX_OBSERVABILITY_BATCH_BYTES}`,
    );
  }
  const batchRecords = observabilityNumber(table, "max_batch_records", 10000);
  if (batchRecords < 1 || batchRecords > 100000) {
    throw new Error("plugin.toml: `[observability].max_batch_records` must be 1..=100000");
  }
  const recordBytes = observabilityNumber(table, "max_record_bytes", 262144);
  if (recordBytes < 1024 || recordBytes > batchBytes) {
    throw new Error(
      "plugin.toml: `[observability].max_record_bytes` must be 1024..=max_batch_bytes",
    );
  }
  const flush = observabilityNumber(table, "flush_interval", 10);
  if (flush < 1 || flush > 60) {
    throw new Error("plugin.toml: `[observability].flush_interval` must be 1..=60");
  }
  if (entrypoints.some((e) => e !== "observabilityDestination" && e !== "provisioning")) {
    throw new Error(
      "plugin.toml: an observability destination exports only `observabilityDestination` (and `provisioning`)",
    );
  }
  const otherWork =
    (m.events?.consumers ?? []).length > 0 ||
    (m.events?.producers ?? []).length > 0 ||
    (m.queues?.consumers ?? []).length > 0 ||
    (m.queues?.producers ?? []).length > 0 ||
    (m.triggers?.jobs ?? []).length > 0 ||
    (m.triggers?.crons ?? []).length > 0 ||
    (m.webhooks ?? []).length > 0 ||
    m.sockets != null ||
    (m.notifications?.types ?? []).length > 0 ||
    (m.ai?.calls ?? []).length > 0;
  if (otherWork) {
    throw new Error(
      "plugin.toml: an observability destination takes no events, queues, jobs, crons, webhooks, sockets, notifications or model calls",
    );
  }
  const network = m.capabilities?.network;
  const reachesNetwork =
    network?.mode === "outbound" ||
    (network?.domains ?? []).length > 0 ||
    (network?.tcp ?? []).length > 0 ||
    (network?.address_cidrs ?? []).length > 0 ||
    (m.settings ?? []).some((setting) => (setting as { network?: unknown }).network != null);
  if (((m.databases ?? []).length > 0 || (m.buckets ?? []).length > 0) && reachesNetwork) {
    throw new Error(
      "plugin.toml: an observability destination binds a database or bucket only with no network access",
    );
  }
  if (table.store != null && typeof table.store !== "boolean") {
    throw new Error("plugin.toml: `[observability].store` must be a boolean");
  }
  if (table.store === true && ((m.buckets ?? []).length === 0 || reachesNetwork)) {
    throw new Error("plugin.toml: an observability store binds a bucket and reaches no network");
  }
  if (table.store !== true && signals.includes("data_points")) {
    throw new Error(
      "plugin.toml: only an observability store (`store = true`) takes `data_points`",
    );
  }
  if (table.store === true && signals.includes("tail")) {
    throw new Error("plugin.toml: an observability store does not take `tail`");
  }
}

/** Keys a `[provisioning]` table may carry. */
const PROVISIONING_KEYS = new Set([
  "provider",
  "grants",
  "token_url",
  "token_permissions",
  "inputs",
  "outputs",
  "deprovision",
]);

/** Grant kinds a `[provisioning]` table may list. */
const PROVISION_GRANTS = new Set(["api_token"]);

/**
 * Whether `text` holds a control character (Unicode `Cc`).
 *
 * @param text - Text to check.
 * @returns True when any character is a control character.
 */
function hasControl(text: string): boolean {
  return /\p{Cc}/u.test(text);
}

/**
 * Checks `[provisioning]` against the entrypoints and settings, with the
 * host's rules and messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a `provisioning` plugin has no table or another plugin
 *   has one, or the provider, grants, token URL, token permissions, inputs or
 *   outputs break their rules.
 */
function validateProvisioning(m: Manifest): void {
  const exported = ((m.entrypoints ?? []) as readonly string[]).includes("provisioning");
  const table = m.provisioning;
  if (table == null) {
    if (exported) {
      throw new Error(
        "plugin.toml: `[provisioning]` is required for a plugin with the `provisioning` entrypoint",
      );
    }
    return;
  }
  if (!exported) {
    throw new Error("plugin.toml: `[provisioning]` needs the `provisioning` entrypoint");
  }
  for (const key of Object.keys(table)) {
    if (!PROVISIONING_KEYS.has(key)) {
      throw new Error(`plugin.toml: \`[provisioning]\` has unknown key \`${key}\``);
    }
  }
  if (typeof table.provider !== "string" || !/^[a-z][a-z0-9-]{0,31}$/.test(table.provider)) {
    throw new Error("plugin.toml: `[provisioning].provider` must match ^[a-z][a-z0-9-]{0,31}$");
  }
  const grants = table.grants;
  if (
    !Array.isArray(grants) ||
    grants.length === 0 ||
    grants.some((grant) => !PROVISION_GRANTS.has(grant)) ||
    new Set(grants).size !== grants.length
  ) {
    throw new Error(
      "plugin.toml: `[provisioning].grants` must list each grant kind once and not be empty",
    );
  }
  const url = table.token_url;
  if (
    url != null &&
    (typeof url !== "string" ||
      !url.startsWith("https://") ||
      new TextEncoder().encode(url).length > 2048 ||
      /\s/u.test(url) ||
      hasControl(url))
  ) {
    throw new Error("plugin.toml: `[provisioning].token_url` must be an https:// URL");
  }
  const permissions = table.token_permissions ?? [];
  if (
    !Array.isArray(permissions) ||
    permissions.length > 16 ||
    !permissions.every(
      (line) =>
        typeof line === "string" &&
        line.trim() !== "" &&
        [...line].length <= 120 &&
        !hasControl(line),
    )
  ) {
    throw new Error(
      "plugin.toml: `[provisioning].token_permissions` takes at most 16 non-empty lines of at most 120 characters",
    );
  }
  const kinds = new Map<string, string>();
  for (const setting of m.settings ?? []) kinds.set(String(setting.key), String(setting.type));
  const seenInputs = new Set<string>();
  for (const key of table.inputs ?? []) {
    const kind = kinds.get(key);
    if (!["string", "bool", "integer", "enum"].includes(kind ?? "") || seenInputs.has(key)) {
      throw new Error(
        `plugin.toml: \`[provisioning].inputs\` entry \`${key}\` must be a declared setting that is not a secret or a table, listed once`,
      );
    }
    seenInputs.add(key);
  }
  const outputs = table.outputs ?? [];
  if (outputs.length === 0) {
    throw new Error("plugin.toml: `[provisioning].outputs` must not be empty");
  }
  const seenOutputs = new Set<string>();
  for (const key of outputs) {
    const kind = kinds.get(key);
    if (
      !["string", "bool", "integer", "enum", "secret"].includes(kind ?? "") ||
      seenOutputs.has(key)
    ) {
      throw new Error(
        `plugin.toml: \`[provisioning].outputs\` entry \`${key}\` must be a declared setting that is not a table, listed once`,
      );
    }
    seenOutputs.add(key);
  }
  if (table.deprovision != null && typeof table.deprovision !== "boolean") {
    throw new Error("plugin.toml: `[provisioning].deprovision` must be a boolean");
  }
}

/**
 * Checks `[metadata_files]` against the entrypoints, with the host's rules and
 * messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a `metadataFiles` plugin has no dialects or another
 *   plugin has the table, or a dialect has a bad or repeated id, no name, no
 *   file names or suffixes, a malformed or repeated name or suffix, no or
 *   unknown fields, a repeated field or credit role, or credit roles that do
 *   not match `credits`.
 */
/** Keys a `[[metadata_files.dialects]]` row may carry (the host's fields). */
const DIALECT_KEYS: ReadonlySet<string> = new Set([
  "id",
  "name",
  "file_names",
  "suffixes",
  "fields",
  "credit_roles",
  "writes",
]);

function validateMetadataFiles(m: Manifest): void {
  const exported = ((m.entrypoints ?? []) as readonly string[]).includes("metadataFiles");
  const table = m.metadata_files;
  if (table == null) {
    if (exported) {
      throw new Error(
        "plugin.toml: `[metadata_files]` is required for a plugin with the `metadataFiles` entrypoint (declare at least one dialect)",
      );
    }
    return;
  }
  if (!exported) {
    throw new Error("plugin.toml: `[metadata_files]` needs the `metadataFiles` entrypoint");
  }
  // The host parses these tables with `deny_unknown_fields`.
  for (const key of Object.keys(table)) {
    if (key !== "dialects") {
      throw new Error(`plugin.toml: \`[metadata_files]\` has unknown key \`${key}\``);
    }
  }
  const dialects = table.dialects ?? [];
  if (dialects.length === 0) {
    throw new Error("plugin.toml: `[metadata_files].dialects` is empty");
  }
  const ids = new Set<string>();
  const claimed = new Set<string>();
  dialects.forEach((dialect, i) => {
    const row = `plugin.toml: metadata_files.dialects[${i}]`;
    for (const key of Object.keys(dialect)) {
      if (!DIALECT_KEYS.has(key)) {
        throw new Error(`${row} has unknown key \`${key}\``);
      }
    }
    if (dialect.writes !== undefined && typeof dialect.writes !== "boolean") {
      throw new Error(`${row}.writes must be a boolean`);
    }
    const id = String(dialect.id ?? "");
    if (!DIALECT_ID.test(id)) {
      throw new Error(`${row}.id \`${id}\` is not an identifier ([a-z][a-z0-9_]{0,63})`);
    }
    if (ids.has(id)) {
      throw new Error(`plugin.toml: metadata_files dialect id \`${id}\` is declared twice`);
    }
    ids.add(id);
    if (!String(dialect.name ?? "").trim()) {
      throw new Error(`${row}.name is required`);
    }
    const names = dialect.file_names ?? [];
    const suffixes = dialect.suffixes ?? [];
    if (names.length === 0 && suffixes.length === 0) {
      throw new Error(`${row} declares no \`file_names\` or \`suffixes\``);
    }
    for (const name of names) {
      if (!isAsciiFileName(name)) {
        throw new Error(`${row}.file_names entry \`${name}\` is not a plain ASCII file name`);
      }
    }
    for (const suffix of suffixes) {
      if (suffix.length < 2 || !suffix.startsWith(".") || !isAsciiFileName(suffix)) {
        throw new Error(
          `${row}.suffixes entry \`${suffix}\` must start with \`.\` and be a plain ASCII file name`,
        );
      }
    }
    for (const name of [...names, ...suffixes]) {
      const key = name.toLowerCase();
      if (claimed.has(key)) {
        throw new Error(`plugin.toml: metadata_files \`${name}\` is claimed twice`);
      }
      claimed.add(key);
    }
    const fields = dialect.fields ?? [];
    for (const field of fields) {
      if (!METADATA_FIELDS.includes(field)) {
        throw new Error(`${row}.fields names unknown field \`${field}\``);
      }
    }
    const roles = dialect.credit_roles ?? [];
    for (const role of roles) {
      if (!CREDIT_ROLES.includes(role)) {
        throw new Error(`${row}.credit_roles names unknown role \`${role}\``);
      }
    }
    if (fields.length === 0) {
      throw new Error(`${row}.fields is empty`);
    }
    const seenFields = new Set<string>();
    for (const field of fields) {
      if (seenFields.has(field)) {
        throw new Error(`${row}.fields names \`${field}\` twice`);
      }
      seenFields.add(field);
    }
    const seenRoles = new Set<string>();
    for (const role of roles) {
      if (seenRoles.has(role)) {
        throw new Error(`${row}.credit_roles names \`${role}\` twice`);
      }
      seenRoles.add(role);
    }
    const credits = fields.includes("credits");
    if (credits && roles.length === 0) {
      throw new Error(`${row}.credit_roles is empty but \`fields\` names \`credits\``);
    }
    if (!credits && roles.length > 0) {
      throw new Error(`${row}.credit_roles needs \`credits\` in \`fields\``);
    }
  });
}

/** `[notifier]` as written in `plugin.toml`. */
export type NotifierToml = {
  /** Destination kinds: `channel`, `personal`; never empty. */
  destinations?: string[];
  /** Whether an instance may carry account mail (needs an `email` field). */
  account_mail?: boolean;
  /** Body formats rendered: `text` (required), `markdown`, `html`. */
  formats?: string[];
  /** Whether the plugin answers `checkDeliverability` (a settings-page button). */
  deliverability_check?: boolean;
  /** What `env.NOTIFY.report` may say later: `delivered`, `delayed`, `bounced`, `complaint`. */
  delivery_reports?: string[];
  /** Fields of a personal destination's address. */
  address_fields?: NotifierAddressFieldToml[];
};

/** One `[[notifier.address_fields]]` row. */
export type NotifierAddressFieldToml = {
  /** Key in the address document (`[a-z][a-z0-9_]{0,63}`). */
  key?: string;
  /** Label shown on the patron's form. */
  label?: string;
  /** Whether a destination must carry it. */
  required?: boolean;
  /** Whether the value is a secret, shown masked and never logged. */
  secret?: boolean;
};

/** One `[[notifications.types]]` row. */
export type NotificationTypeToml = {
  /** Type id (`[a-z][a-z0-9_]{0,63}`), routed as `<plugin id>:<id>`. */
  id?: string;
  /** `operational` or `patron`; `account` is reserved to Bookclerk. */
  audience?: string;
  /** Default severity: `info`, `warning` or `critical`. */
  severity?: string;
  /** Title shown in the routing matrix and on each notification. */
  title?: string;
};

/** Most `[[notifier.address_fields]]` rows (the host's address key cap). */
const MAX_NOTIFIER_ADDRESS_FIELDS = 16;

/** Most `[[notifications.types]]` rows per plugin. */
const MAX_NOTIFICATION_TYPES = 64;

/** Longest notification type title, in UTF-8 bytes. */
const MAX_NOTIFICATION_TITLE_BYTES = 256;

/** Keys `[notifier]` may carry (the host's fields). */
const NOTIFIER_KEYS: ReadonlySet<string> = new Set([
  "destinations",
  "account_mail",
  "formats",
  "deliverability_check",
  "delivery_reports",
  "address_fields",
]);

/** Kinds `[notifier].delivery_reports` may name. */
const DELIVERY_REPORT_KINDS: ReadonlySet<string> = new Set([
  "delivered",
  "delayed",
  "bounced",
  "complaint",
]);

/** Keys a `[[notifier.address_fields]]` row may carry. */
const ADDRESS_FIELD_KEYS: ReadonlySet<string> = new Set(["key", "label", "required", "secret"]);

/** Keys a `[[notifications.types]]` row may carry. */
const NOTIFICATION_TYPE_KEYS: ReadonlySet<string> = new Set([
  "id",
  "audience",
  "severity",
  "title",
]);

/**
 * Checks `[notifier]` against the entrypoints, with the host's rules and
 * messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a `notifier` plugin has no table or another plugin has
 *   one, or the table has no, unknown or repeated destinations, formats
 *   without `text`, unknown or repeated delivery reports, address fields that do not match `personal`, a bad,
 *   repeated or unlabelled field, no required field, or `account_mail`
 *   without a required, non-secret `email` field.
 */
function validateNotifier(m: Manifest): void {
  const exported = ((m.entrypoints ?? []) as readonly string[]).includes("notifier");
  const table = m.notifier;
  if (table == null) {
    if (exported) {
      throw new Error(
        "plugin.toml: `[notifier]` is required for a plugin with the `notifier` entrypoint",
      );
    }
    return;
  }
  if (!exported) {
    throw new Error("plugin.toml: `[notifier]` needs the `notifier` entrypoint");
  }
  for (const key of Object.keys(table)) {
    if (!NOTIFIER_KEYS.has(key)) {
      throw new Error(`plugin.toml: \`[notifier]\` has unknown key \`${key}\``);
    }
  }
  if (table.account_mail !== undefined && typeof table.account_mail !== "boolean") {
    throw new Error("plugin.toml: `[notifier].account_mail` must be a boolean");
  }
  if (table.deliverability_check !== undefined && typeof table.deliverability_check !== "boolean") {
    throw new Error("plugin.toml: `[notifier].deliverability_check` must be a boolean");
  }
  const destinations = table.destinations ?? [];
  for (const kind of destinations) {
    if (kind !== "channel" && kind !== "personal") {
      throw new Error(`plugin.toml: \`[notifier].destinations\` names unknown kind \`${kind}\``);
    }
  }
  if (destinations.length === 0) {
    throw new Error("plugin.toml: `[notifier].destinations` is empty");
  }
  if (new Set(destinations).size !== destinations.length) {
    throw new Error("plugin.toml: `[notifier].destinations` names a kind twice");
  }
  const formats = table.formats ?? ["text"];
  for (const format of formats) {
    if (format !== "text" && format !== "markdown" && format !== "html") {
      throw new Error(`plugin.toml: \`[notifier].formats\` names unknown format \`${format}\``);
    }
  }
  if (new Set(formats).size !== formats.length) {
    throw new Error("plugin.toml: `[notifier].formats` names a format twice");
  }
  if (!formats.includes("text")) {
    throw new Error("plugin.toml: `[notifier].formats` must include `text`");
  }
  const reports = table.delivery_reports ?? [];
  for (const kind of reports) {
    if (!DELIVERY_REPORT_KINDS.has(kind)) {
      throw new Error(
        `plugin.toml: \`[notifier].delivery_reports\` names unknown kind \`${kind}\``,
      );
    }
  }
  if (new Set(reports).size !== reports.length) {
    throw new Error("plugin.toml: `[notifier].delivery_reports` names a kind twice");
  }
  const fields = table.address_fields ?? [];
  const personal = destinations.includes("personal");
  if (personal && fields.length === 0) {
    throw new Error(
      "plugin.toml: `[notifier]` sends to `personal` destinations but declares no `[[notifier.address_fields]]`",
    );
  }
  if (!personal && fields.length > 0) {
    throw new Error(
      "plugin.toml: `[[notifier.address_fields]]` needs `personal` in `[notifier].destinations`",
    );
  }
  if (fields.length > MAX_NOTIFIER_ADDRESS_FIELDS) {
    throw new Error(
      `plugin.toml: \`[[notifier.address_fields]]\` declares more than ${MAX_NOTIFIER_ADDRESS_FIELDS} fields`,
    );
  }
  const keys = new Set<string>();
  fields.forEach((field, i) => {
    const row = `plugin.toml: notifier.address_fields[${i}]`;
    for (const key of Object.keys(field)) {
      if (!ADDRESS_FIELD_KEYS.has(key)) {
        throw new Error(`${row} has unknown key \`${key}\``);
      }
    }
    for (const flag of ["required", "secret"] as const) {
      if (field[flag] !== undefined && typeof field[flag] !== "boolean") {
        throw new Error(`${row}.${flag} must be a boolean`);
      }
    }
    const key = String(field.key ?? "");
    if (!DIALECT_ID.test(key)) {
      throw new Error(`${row}.key \`${key}\` is not an identifier ([a-z][a-z0-9_]{0,63})`);
    }
    if (keys.has(key)) {
      throw new Error(`plugin.toml: notifier address field \`${key}\` is declared twice`);
    }
    keys.add(key);
    if (!String(field.label ?? "").trim()) {
      throw new Error(`${row}.label is required`);
    }
  });
  if (personal && !fields.some((field) => field.required === true)) {
    throw new Error("plugin.toml: `[[notifier.address_fields]]` needs at least one required field");
  }
  if (
    table.account_mail === true &&
    !fields.some((f) => f.key === "email" && f.required === true && f.secret !== true)
  ) {
    throw new Error(
      "plugin.toml: `[notifier].account_mail` needs a required, non-secret `email` address field",
    );
  }
}

/**
 * Checks `[[notifications.types]]`, with the host's rules and messages
 * (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} For too many rows, unknown keys, a bad or repeated id, an
 *   unknown or `account` audience, an unknown severity, or a blank, multi-line
 *   or over-long title.
 */
function validateNotificationTypes(m: Manifest): void {
  const table = m.notifications;
  if (table == null) return;
  for (const key of Object.keys(table)) {
    if (key !== "types") {
      throw new Error(`plugin.toml: \`[notifications]\` has unknown key \`${key}\``);
    }
  }
  const types = table.types ?? [];
  if (types.length > MAX_NOTIFICATION_TYPES) {
    throw new Error(
      `plugin.toml: \`[[notifications.types]]\` declares more than ${MAX_NOTIFICATION_TYPES} types`,
    );
  }
  const ids = new Set<string>();
  types.forEach((row_type, i) => {
    const row = `plugin.toml: notifications.types[${i}]`;
    for (const key of Object.keys(row_type)) {
      if (!NOTIFICATION_TYPE_KEYS.has(key)) {
        throw new Error(`${row} has unknown key \`${key}\``);
      }
    }
    const id = String(row_type.id ?? "");
    if (!DIALECT_ID.test(id)) {
      throw new Error(`${row}.id \`${id}\` is not an identifier ([a-z][a-z0-9_]{0,63})`);
    }
    if (ids.has(id)) {
      throw new Error(`plugin.toml: notification type \`${id}\` is declared twice`);
    }
    ids.add(id);
    const audience = String(row_type.audience ?? "");
    if (audience === "account") {
      throw new Error(`${row}.audience \`account\` is reserved to Bookclerk`);
    }
    if (audience !== "operational" && audience !== "patron") {
      throw new Error(`${row}.audience must be \`operational\` or \`patron\``);
    }
    const severity = row_type.severity ?? "info";
    if (severity !== "info" && severity !== "warning" && severity !== "critical") {
      throw new Error(`${row}.severity must be \`info\`, \`warning\` or \`critical\``);
    }
    const title = typeof row_type.title === "string" ? row_type.title : "";
    // eslint-disable-next-line no-control-regex
    const control = /[\u0000-\u001f\u007f-\u009f]/.test(title);
    const bytes = new TextEncoder().encode(title).length;
    if (!title.trim() || bytes > MAX_NOTIFICATION_TITLE_BYTES || control) {
      throw new Error(
        `${row}.title must be one line of 1 to ${MAX_NOTIFICATION_TITLE_BYTES} bytes`,
      );
    }
  });
}

/** Model tasks `[ai].serves` and `[ai].calls` may name. */
export const AI_TASK_NAMES = ["textEmbeddings", "speechToText"] as const;

/** Plugin id that names task aliases (`@library/text-embeddings`). */
const AI_ALIAS_NAMESPACE = "library";

/**
 * Checks `[ai]` against the entrypoints, with the host's rules and messages
 * (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a plugin with the `ai` entrypoint serves no task or
 *   another plugin serves one, for unknown keys or tasks, a task named twice,
 *   or a model plugin whose id is `library`.
 */
function validateAi(m: Manifest): void {
  const exported = ((m.entrypoints ?? []) as readonly string[]).includes("ai");
  const table = m.ai ?? {};
  for (const key of Object.keys(table)) {
    if (key !== "serves" && key !== "calls") {
      throw new Error(`plugin.toml: \`[ai]\` has unknown key \`${key}\``);
    }
  }
  const serves = table.serves ?? [];
  const calls = table.calls ?? [];
  if (exported && serves.length === 0) {
    throw new Error("plugin.toml: `[ai].serves` is required for a plugin with the `ai` entrypoint");
  }
  if (!exported && serves.length > 0) {
    throw new Error("plugin.toml: `[ai].serves` needs the `ai` entrypoint");
  }
  if (exported && m.id === AI_ALIAS_NAMESPACE) {
    throw new Error(
      `plugin.toml: a plugin with the \`ai\` entrypoint cannot have the id \`${AI_ALIAS_NAMESPACE}\`, which names task aliases`,
    );
  }
  for (const [list, tasks] of [
    ["serves", serves],
    ["calls", calls],
  ] as const) {
    const seen = new Set<string>();
    for (const task of tasks) {
      if (!(AI_TASK_NAMES as readonly string[]).includes(task)) {
        throw new Error(`plugin.toml: \`[ai].${list}\` names unknown task \`${task}\``);
      }
      if (seen.has(task)) {
        throw new Error(`plugin.toml: \`[ai].${list}\` names the task \`${task}\` twice`);
      }
      seen.add(task);
    }
  }
}

/** Entrypoint wire names accepted in `entrypoints`. */
export const ENTRYPOINT_NAMES = [
  "storefront",
  "storage",
  "databaseAdapter",
  "remoteLibrary",
  "cli",
  "oidc",
  "metadata",
  "mediaDownload",
  "metadataFiles",
  "notifier",
  "ingress",
  "ai",
  "provisioning",
  "observabilityDestination",
] as const;

const LOGO_EXTENSIONS = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico"] as const;

/**
 * Validates a plugin id against the strict grammar.
 *
 * Mirrors Rust `validate_plugin_id`: `[a-z0-9_]{2,32}` with no leading/trailing
 * `_` and no `__`. Ids are globally unique across kinds. Leading/trailing
 * whitespace is rejected (non-lossy), not trimmed.
 *
 * @param id - Candidate plugin id from `plugin.toml`.
 * @throws {Error} When the id violates the grammar.
 *
 * @example
 * ```ts
 * validatePluginId("echo_source");
 * ```
 */
export function validatePluginId(id: string): void {
  if (id !== id.trim()) {
    throw new Error(`plugin id \`${id}\` must not have leading or trailing whitespace`);
  }
  if (id.length < 2 || id.length > 32) {
    throw new Error(`plugin id \`${id}\` must be 2–32 characters`);
  }
  if (![...id].every((c) => /[a-z0-9_]/.test(c))) {
    throw new Error(`plugin id \`${id}\` must be lowercase ascii letters, digits, or \`_\``);
  }
  if (id.startsWith("_") || id.endsWith("_") || id.includes("__")) {
    throw new Error(`plugin id \`${id}\` must not start/end with \`_\` or contain \`__\``);
  }
}

/**
 * Classifies and validates a `plugin.toml` `logo` value.
 *
 * Mirrors Rust `validate_logo`: either an `http(s)` URL or a relative embedded
 * image path under the plugin root.
 *
 * @param raw - Raw logo string from the manifest.
 * @returns Discriminated logo kind with the validated value.
 * @throws {Error} When the logo is empty, unsafe, or uses a disallowed scheme.
 */
export function validateLogo(
  raw: string,
): { kind: "remote"; value: string } | { kind: "embedded"; value: string } {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("plugin.toml: `logo` must not be empty (omit the key instead)");
  }
  if (trimmed.includes("\0")) {
    throw new Error("plugin.toml: `logo` must not contain NUL");
  }
  // Absolute URLs (any scheme) via WHATWG URL — only http/https allowed.
  // Relative image paths throw from the constructor and use path validation.
  // Do not catch errors from validateParsedUrl (scheme/userinfo/host checks).
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    // An http(s) URL that fails to parse is a broken URL, never a path:
    // `https://?logo.png` has an empty host, which the embedded-path rules
    // would otherwise accept.
    const http = /^https?:(.*)$/is.exec(urlView(trimmed));
    if (http) {
      throw new Error(
        authorityHostIsEmpty(http[1]!)
          ? "plugin.toml: `logo` URL is missing a host"
          : "plugin.toml: `logo` URL is not a valid URL",
      );
    }
    return validateEmbeddedPath(trimmed);
  }
  return validateParsedUrl(parsed, trimmed);
}

/** Longest `description` a manifest may carry, in Unicode code points. */
const MAX_DESCRIPTION_CHARS = 300;

/**
 * Validates a `plugin.toml` `description` value.
 *
 * Mirrors Rust `validate_description`: one line of plain text.
 *
 * @param raw - Raw description string from the manifest.
 * @throws {Error} When the text has a line break or another control
 *   character, is blank, or is too long.
 */
export function validateDescription(raw: string): void {
  if (/[\p{Cc}\u2028\u2029]/u.test(raw)) {
    throw new Error("plugin.toml: `description` must be one line without control characters");
  }
  if (/^\p{White_Space}*$/u.test(raw)) {
    throw new Error("plugin.toml: `description` must not be empty (omit the key instead)");
  }
  if ([...raw].length > MAX_DESCRIPTION_CHARS) {
    throw new Error(
      `plugin.toml: \`description\` must be at most ${MAX_DESCRIPTION_CHARS} characters`,
    );
  }
}

/**
 * The logo text as a WHATWG URL parser reads it: ASCII tab, LF and CR
 * removed, then leading and trailing C0 controls and spaces stripped.
 *
 * @param original - Trimmed `logo` text.
 * @returns The normalized text the authority checks look at.
 */
function urlView(original: string): string {
  // eslint-disable-next-line no-control-regex
  return original.replace(/[\t\n\r]/g, "").replace(/^[\u0000-\u0020]+|[\u0000-\u0020]+$/g, "");
}

/**
 * Whether the authority after an http(s) scheme names no host: nothing
 * between `//` and the first `/`, `\`, `?` or `#`, once userinfo and a port
 * are set aside.
 *
 * @param afterScheme - Text after the scheme's colon.
 * @returns `true` when no host was typed.
 */
function authorityHostIsEmpty(afterScheme: string): boolean {
  if (!afterScheme.startsWith("//")) return true;
  const authority = afterScheme.slice(2).split(/[/\\?#]/)[0] ?? "";
  const at = authority.lastIndexOf("@");
  let host = at === -1 ? authority : authority.slice(at + 1);
  if (!host.startsWith("[")) host = host.split(":")[0] ?? "";
  return host.trim() === "";
}

function validateParsedUrl(parsed: URL, original: string): { kind: "remote"; value: string } {
  const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
  if (scheme !== "http" && scheme !== "https") {
    throw new Error(
      `plugin.toml: \`logo\` URL must use http:// or https:// (got scheme \`${scheme}\`)`,
    );
  }
  // Every checker requires an authority as typed: exactly `//` after the
  // scheme's colon, then a host character. WHATWG skips extra or missing
  // slashes (`https:///a.png`, `https:a.png` both get host `a.png`), and
  // Python's urllib reads those as hostless, so all three refuse them.
  // Tab, LF and CR are dropped and C0 controls stripped first, as WHATWG
  // parsing does.
  if (!/^[a-z][a-z0-9+.-]*:\/\/[^/\\]/i.test(urlView(original))) {
    throw new Error("plugin.toml: `logo` URL is missing a host");
  }
  if (parsed.username || parsed.password) {
    throw new Error("plugin.toml: `logo` URL must not include userinfo (user:pass@host)");
  }
  const host = parsed.hostname.trim();
  if (!host || host === "." || host === "..") {
    throw new Error("plugin.toml: `logo` URL is missing a host");
  }
  return { kind: "remote", value: original };
}

function validateEmbeddedPath(trimmed: string): { kind: "embedded"; value: string } {
  const path = trimmed.replace(/\\/g, "/");
  if (path.startsWith("/") || path.startsWith("~")) {
    throw new Error("plugin.toml: embedded `logo` must be a relative path under the plugin root");
  }
  if (path.length >= 2 && path.charCodeAt(1) === 58 /* : */) {
    throw new Error("plugin.toml: embedded `logo` must be a relative path (no drive letter)");
  }
  if (path.startsWith("//")) {
    throw new Error("plugin.toml: embedded `logo` must be a relative path (no UNC)");
  }
  const segments: string[] = [];
  for (const seg of path.split("/")) {
    if (!seg || seg === ".") continue;
    if (seg === "..") {
      throw new Error("plugin.toml: embedded `logo` must not contain `..` segments");
    }
    segments.push(seg);
  }
  if (segments.length === 0) {
    throw new Error("plugin.toml: embedded `logo` path is empty after normalization");
  }
  const normalized = segments.join("/");
  const lowerPath = normalized.toLowerCase();
  if (!LOGO_EXTENSIONS.some((ext) => lowerPath.endsWith(ext))) {
    throw new Error(
      `plugin.toml: embedded \`logo\` must end with one of ${LOGO_EXTENSIONS.join(", ")}`,
    );
  }
  return { kind: "embedded", value: normalized };
}

/**
 * Validates a parsed {@link Manifest} against semantic manifest rules.
 *
 * Checks id grammar, `api_version`, entrypoints / triggers, runtime-specific
 * required fields, and workerd network domain requirements.
 *
 * @param m - Manifest object (typically from `smol-toml`).
 * @throws {Error} When any semantic rule fails (message prefixed with `plugin.toml:`).
 */
export function validateManifest(m: Manifest): void {
  // Checks run in the host's order (`PluginManifest::validate`), so a
  // manifest that breaks two rules gets the same first error everywhere.
  // The host refuses an unknown `credentials` value while decoding, before
  // any rule runs.
  const credentials: unknown = m.credentials;
  if (credentials != null && credentials !== "shareable" && credentials !== "single_keeper") {
    throw new Error("plugin.toml: `credentials` must be `shareable` or `single_keeper`");
  }
  // So is a `description` of another type.
  const description: unknown = m.description;
  if (description != null && typeof description !== "string") {
    throw new Error("plugin.toml: `description` must be a string");
  }
  // Schedules decode with the rest of the manifest, so a bad one is reported
  // before any rule.
  decodeCrons(m.triggers?.crons ?? []);
  if (!m.id || !String(m.id).trim()) {
    throw new Error("plugin.toml: `id` is required");
  }
  try {
    // Validate the raw id (non-lossy): do not trim before grammar checks.
    validatePluginId(String(m.id));
  } catch (err) {
    throw new Error(`plugin.toml: ${(err as Error).message}`);
  }
  if (m.api_version !== 3) {
    throw new Error("plugin.toml: `api_version` must be 3");
  }
  // An unknown entrypoint name is a parse error on the host, before any rule.
  validateEntrypointNames(m);
  if (m.logo != null) {
    validateLogo(String(m.logo));
  }
  if (description != null) {
    validateDescription(description);
  }
  validateMedia(m);
  validateSourceIds(m);
  validateAcquire(m);
  validateAccountPermissions(m);
  validateMetadata(m);
  validateWebhooks(m);
  validateMetadataFiles(m);
  validateNotifier(m);
  validateNotificationTypes(m);
  validateIngress(m);
  validateProvisioning(m);
  validateObservability(m);
  validateAi(m);
  validateTheme(m);
  // `validateTheme` allowed nothing the rules below are about.
  if (m.runtime === "data") return;
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  if (m.credentials != null && !entrypoints.includes("storefront")) {
    throw new Error(
      "plugin.toml: `credentials` needs the `storefront` entrypoint (only storefronts connect store accounts)",
    );
  }
  validateOidcClients(m);
  const runtime = m.runtime ?? "native";
  if (runtime === "native") {
    if (!m.command || !String(m.command).trim()) {
      throw new Error('plugin.toml: `command` is required when runtime = "native"');
    }
  } else if (runtime === "workerd") {
    if (!m.workerd) {
      throw new Error(
        'plugin.toml: `[workerd]` / runtime.workerd is required when runtime = "workerd"',
      );
    }
    if (typeof m.workerd.compatibility_date !== "string" || !m.workerd.compatibility_date.trim()) {
      throw new Error("plugin.toml: workerd.compatibility_date is required");
    }
    if (!m.workerd.main_module?.trim()) {
      throw new Error("plugin.toml: workerd.main_module is required");
    }
    validateAuthorCompatibilityDate(m.workerd.compatibility_date);
    validateModuleDeclarations(m.workerd.main_module, m.modules ?? []);
    validateAuthorCompatibilityFlags(m.workerd.compatibility_flags ?? [], declaresPython(m));
  } else {
    throw new Error(`plugin.toml: unknown runtime ${runtime}`);
  }
  const network = m.capabilities?.network;
  if (m.sockets && network?.mode !== "outbound") {
    throw new Error(
      'plugin.toml: [sockets] needs capabilities.network.mode = "outbound" (every socket URL must pass the network grant)',
    );
  }
  const domains = network?.domains ?? [];
  if (runtime === "native" && domains.length > 0) {
    throw new Error(
      'plugin.toml: capabilities.network.domains is only valid for runtime = "workerd" (native guests use capabilities.network.tcp for mediated connect(); omit domains)',
    );
  }
  // `fetch` needs `domains`, a host-held `tls://` stream `tcp`; a network
  // setting names its own server.
  if (
    runtime === "workerd" &&
    network?.mode === "outbound" &&
    domains.length === 0 &&
    (network.tcp ?? []).length === 0 &&
    !(m.settings ?? []).some((setting) => (setting as { network?: unknown }).network != null)
  ) {
    throw new Error(
      'plugin.toml: capabilities.network.domains, tcp or a network setting is required when runtime = "workerd" and mode = "outbound"',
    );
  }
  validateNetworkGrants(m);
  validateOwnUserAgent(m);
  validateHostGrants(m);
  validateSurface(m);
  if (m.cli != null && !entrypoints.includes("cli")) {
    throw new Error('plugin.toml: `[cli]` requires `"cli"` in `entrypoints`');
  }
  validateSettings(m);
  if ((m.oidc?.clients?.length ?? 0) > 0 && !entrypoints.includes("oidc")) {
    throw new Error('plugin.toml: `[[oidc.clients]]` requires `"oidc"` in `entrypoints`');
  }
  validateBindings(m);
  validateTriggers(m);
  validateEventTables(m);
  validateBindingRows(m);
  validateQueues(m);
  validateLinkCodes(m);
  validateKvNamespaces(m);
}

/** Top-level keys a `runtime = "data"` manifest may have. */
const DATA_KEYS: ReadonlySet<string> = new Set([
  "api_version",
  "id",
  "name",
  "description",
  "version",
  "logo",
  "runtime",
  "theme",
  "capabilities",
]);

/**
 * Whether a path stays inside the package: at most 200 characters, segments
 * of letters, digits, `.`, `_` and `-` joined with `/`, none starting with a
 * dot.
 *
 * @param path - A path as the author wrote it.
 * @param extension - What it must end with, with the dot.
 * @returns True for a path the host accepts.
 */
export function isPackageFile(path: string, extension: string): boolean {
  return (
    path.length <= 200 &&
    path.endsWith(extension) &&
    path.split("/").every((part) => /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(part))
  );
}

/**
 * Checks `[theme]` against `runtime`, and that a package without a guest
 * declares nothing only a guest could use, with the host's rules and
 * messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When `[theme]` and `runtime = "data"` do not come together,
 *   the file path could leave the package, or another key or capability is
 *   declared.
 */
function validateTheme(m: Manifest): void {
  const theme = m.theme;
  if (m.runtime !== "data") {
    if (theme != null) throw new Error('plugin.toml: `[theme]` needs runtime = "data"');
    return;
  }
  if (theme == null) {
    throw new Error('plugin.toml: `[theme]` is required when runtime = "data"');
  }
  for (const key of Object.keys(theme)) {
    if (key !== "file") throw new Error(`plugin.toml: \`[theme]\` has unknown key \`${key}\``);
  }
  if (typeof theme.file !== "string" || !isPackageFile(theme.file, ".json")) {
    throw new Error(
      "plugin.toml: `[theme].file` must be the relative path of a .json file in the package",
    );
  }
  const other = Object.keys(m)
    .sort()
    .find((key) => !DATA_KEYS.has(key));
  if (other !== undefined) {
    throw new Error(
      `plugin.toml: \`${other}\` is not allowed when runtime = "data" (a theme has no code, settings or bindings)`,
    );
  }
  const capabilities = (m.capabilities ?? {}) as Record<string, unknown>;
  const network = (capabilities.network ?? {}) as Record<string, unknown>;
  if (
    Object.keys(capabilities).some((key) => key !== "network") ||
    Object.keys(network).some((key) => key !== "mode") ||
    network.mode !== "deny"
  ) {
    throw new Error(
      'plugin.toml: `[capabilities]` may only say network.mode = "deny" when runtime = "data"',
    );
  }
}

/** Work kinds a `[media].works` entry may name. */
const MEDIA_WORK_KINDS = ["unspecified", "book", "podcast"];

/** Carriers a `[media].lists` / `[media].fetches` entry may name. */
const MEDIA_CARRIERS = ["unspecified", "audio", "ebook", "print"];

/**
 * Checks `[media]` against the entrypoints, with the host's rules and
 * messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a storefront or metadata provider has no table or an
 *   empty `works` / `lists`, another plugin has one, a list names an unknown
 *   kind or `unspecified`, or `fetches` is declared by a metadata provider or
 *   names a carrier `lists` does not.
 */
function validateMedia(m: Manifest): void {
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  const storefront = entrypoints.includes("storefront");
  const metadata = entrypoints.includes("metadata");
  const media = m.media;
  if (media == null) {
    if (storefront || metadata) {
      throw new Error(
        "plugin.toml: `[media]` is required for a plugin with the `storefront` or `metadata` entrypoint (declare `works` and `lists`)",
      );
    }
    return;
  }
  if (!storefront && !metadata) {
    throw new Error("plugin.toml: `[media]` needs the `storefront` or `metadata` entrypoint");
  }
  const works = media.works ?? [];
  const lists = media.lists ?? [];
  const fetches = media.fetches ?? [];
  for (const [field, values, known] of [
    ["works", works, MEDIA_WORK_KINDS],
    ["lists", lists, MEDIA_CARRIERS],
    ["fetches", fetches, MEDIA_CARRIERS],
  ] as const) {
    for (const value of values) {
      if (!known.includes(value)) {
        throw new Error(`plugin.toml: \`[media].${field}\` names unknown kind \`${value}\``);
      }
    }
  }
  if (works.length === 0) {
    throw new Error("plugin.toml: `[media].works` is empty");
  }
  if (lists.length === 0) {
    throw new Error("plugin.toml: `[media].lists` is empty");
  }
  for (const [field, values] of [
    ["works", works],
    ["lists", lists],
    ["fetches", fetches],
  ] as const) {
    if (values.includes("unspecified")) {
      throw new Error(`plugin.toml: \`[media].${field}\` names \`unspecified\``);
    }
  }
  if (!storefront && fetches.length > 0) {
    throw new Error("plugin.toml: `[media].fetches` needs the `storefront` entrypoint");
  }
  const unlisted = fetches.find((kind) => !lists.includes(kind));
  if (unlisted !== undefined) {
    throw new Error(
      `plugin.toml: \`[media].fetches\` names \`${unlisted}\`, which \`lists\` does not`,
    );
  }
}

/** Most labels each list of `[source_ids]` may hold. */
const MAX_SOURCE_ID_LABELS = 32;

/**
 * Checks `[source_ids]` against the entrypoints, then its labels, with the
 * host's rules and messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a plugin that reports no books has the table, both
 *   lists are empty, a list is too long or repeats a label, or a label is
 *   reserved or has another form.
 */
function validateSourceIds(m: Manifest): void {
  const table = m.source_ids;
  if (table == null) return;
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  if (!["storefront", "metadata", "metadataFiles"].some((e) => entrypoints.includes(e))) {
    throw new Error(
      "plugin.toml: `[source_ids]` needs the `storefront`, `metadata` or `metadataFiles` entrypoint",
    );
  }
  for (const key of Object.keys(table)) {
    if (key !== "editions" && key !== "works") {
      throw new Error(`plugin.toml: \`[source_ids]\` has unknown key \`${key}\``);
    }
  }
  const editions = table.editions ?? [];
  const works = table.works ?? [];
  if (editions.length === 0 && works.length === 0) {
    throw new Error("plugin.toml: `[source_ids]` names no label in `editions` or `works`");
  }
  for (const [field, labels] of [
    ["editions", editions],
    ["works", works],
  ] as const) {
    if (labels.length > MAX_SOURCE_ID_LABELS) {
      throw new Error(
        `plugin.toml: \`[source_ids].${field}\` lists ${labels.length} labels; max is ${MAX_SOURCE_ID_LABELS}`,
      );
    }
    const seen = new Set<string>();
    for (const label of labels) {
      if (!SOURCE_LABEL.test(label)) {
        throw new Error(
          `plugin.toml: \`[source_ids].${field}\` label \`${label}\` is not 1 to 64 lower-case letters, digits, \`-\` or \`_\``,
        );
      }
      if (RESERVED_SOURCE_LABELS.includes(label)) {
        throw new Error(
          `plugin.toml: \`[source_ids].${field}\` label \`${label}\` is reserved; use its identifier scheme`,
        );
      }
      if (seen.has(label)) {
        throw new Error(`plugin.toml: \`[source_ids].${field}\` lists \`${label}\` twice`);
      }
      seen.add(label);
    }
  }
}

/** Methods `[metadata.call_units]` prices, in check order. */
const METADATA_CALL_METHODS = ["lookup", "search", "chapters", "editions"] as const;

/**
 * True when `raw` is a whole number from `min` to `max`.
 *
 * @param raw - Parsed TOML value.
 * @param min - Smallest allowed value.
 * @param max - Largest allowed value.
 * @returns Whether the value is in range.
 */
function wholeInRange(raw: unknown, min: number, max: number): boolean {
  const value = typeof raw === "bigint" ? Number(raw) : raw;
  return typeof value === "number" && Number.isInteger(value) && value >= min && value <= max;
}

/**
 * Checks `[metadata]` against the entrypoints and settings, then its own
 * values, with the host's rules and messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a plugin without the `metadata` entrypoint declares
 *   the table, `account` lacks the `storefront` entrypoint or an account
 *   setting, or a value is out of range or missing the field it needs.
 */
function validateMetadata(m: Manifest): void {
  const metadata = m.metadata;
  if (metadata == null) {
    return;
  }
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  if (!entrypoints.includes("metadata")) {
    throw new Error("plugin.toml: `[metadata]` needs the `metadata` entrypoint");
  }
  if (metadata.account !== undefined) {
    if (metadata.account !== "lookup") {
      throw new Error("plugin.toml: `[metadata].account` must be `lookup`");
    }
    if (!entrypoints.includes("storefront")) {
      throw new Error(
        "plugin.toml: `[metadata].account` needs the `storefront` entrypoint (the account is one this plugin connects)",
      );
    }
    const settings = (m.settings ?? []) as SettingEntry[];
    if (!settings.some((spec) => spec.type === "account")) {
      throw new Error(
        'plugin.toml: `[metadata].account` needs a `type = "account"` entry in [[settings]]',
      );
    }
  }
  if (metadata.units_per_day !== undefined) {
    if (metadata.account === undefined) {
      throw new Error("plugin.toml: `[metadata].units_per_day` needs `account`");
    }
    if (!wholeInRange(metadata.units_per_day, 1, 10_000_000)) {
      throw new Error("plugin.toml: `[metadata].units_per_day` must be between 1 and 10000000");
    }
  }
  if (metadata.daily_share_percent !== undefined) {
    if (metadata.units_per_day === undefined) {
      throw new Error("plugin.toml: `[metadata].daily_share_percent` needs `units_per_day`");
    }
    if (!wholeInRange(metadata.daily_share_percent, 1, 100)) {
      throw new Error("plugin.toml: `[metadata].daily_share_percent` must be between 1 and 100");
    }
  }
  if (metadata.call_units !== undefined) {
    if (metadata.units_per_day === undefined) {
      throw new Error("plugin.toml: `[metadata.call_units]` needs `units_per_day`");
    }
    for (const method of METADATA_CALL_METHODS) {
      const raw: unknown = metadata.call_units[method];
      if (raw !== undefined && !wholeInRange(raw, 0, 1000)) {
        throw new Error(
          `plugin.toml: \`[metadata.call_units].${method}\` must be between 0 and 1000`,
        );
      }
    }
  }
}

/** Each `[acquire]` field with its allowed range, in check order. */
const ACQUIRE_RANGES = [
  ["downloads_per_day", 1, 10_000],
  ["min_gap_seconds", 0, 86_400],
  ["cooldown_seconds", 1, 604_800],
] as const;

/**
 * Checks `[acquire]` against the entrypoints and its ranges, with the host's
 * rules and messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} When a plugin without the `storefront` entrypoint declares
 *   the table, the table names a field the host does not know, or a value is
 *   not a whole number in its range.
 */
function validateAcquire(m: Manifest): void {
  const acquire = m.acquire;
  if (acquire == null) {
    return;
  }
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  if (!entrypoints.includes("storefront")) {
    throw new Error("plugin.toml: `[acquire]` needs the `storefront` entrypoint");
  }
  // A TOML table parses to a plain object; an array, a date (an object with
  // no keys of its own) or any other value is not one.
  const table: unknown = acquire;
  const proto: unknown =
    typeof table === "object" && table !== null ? Object.getPrototypeOf(table) : undefined;
  if (Array.isArray(table) || (proto !== Object.prototype && proto !== null)) {
    throw new Error("plugin.toml: `[acquire]` must be a table");
  }
  const known: readonly string[] = ACQUIRE_RANGES.map(([field]) => field);
  const unknown = Object.keys(acquire).filter((key) => !known.includes(key));
  if (unknown.length > 0) {
    throw new Error(
      `plugin.toml: \`[acquire]\`: unknown field \`${unknown[0]}\` (expected ${known.join(", ")})`,
    );
  }
  for (const [field, min, max] of ACQUIRE_RANGES) {
    const raw: unknown = acquire[field];
    if (raw === undefined) {
      continue;
    }
    const value = typeof raw === "bigint" ? Number(raw) : raw;
    if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) {
      throw new Error(`plugin.toml: \`[acquire].${field}\` must be between ${min} and ${max}`);
    }
  }
}

/** Most `[[account_permissions]]` rows one plugin may declare. */
const MAX_ACCOUNT_PERMISSIONS = 8;

/** Longest `[[account_permissions]]` key, in bytes. */
const MAX_PERMISSION_KEY_BYTES = 64;

/** Each text of an `[[account_permissions]]` row with its longest length in characters. */
const ACCOUNT_PERMISSION_TEXTS = [
  ["title", 120],
  ["description", 600],
] as const;

/**
 * Checks `[[account_permissions]]` against the entrypoints and its own
 * rules, with the host's messages (`manifest-cases.json`).
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad row by its index.
 */
function validateAccountPermissions(m: Manifest): void {
  const raw: unknown = m.account_permissions ?? [];
  if (!Array.isArray(raw)) {
    throw new Error("plugin.toml: `account_permissions` must be an array of tables");
  }
  const rows = raw as ReadonlyArray<Readonly<Record<string, unknown>>>;
  if (rows.length === 0) return;
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  if (!entrypoints.includes("storefront")) {
    throw new Error("plugin.toml: `[[account_permissions]]` needs the `storefront` entrypoint");
  }
  if (rows.length > MAX_ACCOUNT_PERMISSIONS) {
    throw new Error(`plugin.toml: at most ${MAX_ACCOUNT_PERMISSIONS} [[account_permissions]] rows`);
  }
  const keys = new Set<string>();
  for (const [i, row] of rows.entries()) {
    const field = `plugin.toml: account_permissions[${i}]`;
    const key = row.key;
    if (
      typeof key !== "string" ||
      !/^[a-z][a-z0-9_]*$/.test(key) ||
      key.length > MAX_PERMISSION_KEY_BYTES
    ) {
      throw new Error(
        `${field}.key must be \`[a-z][a-z0-9_]*\` and at most ${MAX_PERMISSION_KEY_BYTES} chars`,
      );
    }
    if (keys.has(key)) {
      throw new Error(`${field}.key repeats an earlier row`);
    }
    keys.add(key);
    for (const [name, max] of ACCOUNT_PERMISSION_TEXTS) {
      const value = row[name];
      const text = typeof value === "string" ? value.trim() : "";
      // eslint-disable-next-line no-control-regex
      const hasControl = /[\u0000-\u001f\u007f-\u009f]/.test(text);
      if (!text || [...text].length > max || hasControl) {
        throw new Error(`${field}.${name} must be one line of 1 to ${max} characters`);
      }
    }
  }
}

/** Most hosts one `[capabilities.network.own_user_agent]` table may list. */
const MAX_OWN_USER_AGENT_HOSTS = 32;

/** Most hosts one `[capabilities.media_hosts]` table may list. */
const MAX_MEDIA_HOSTS = 32;

/** Longest `own_user_agent.reason`, in characters. */
const MAX_OWN_USER_AGENT_REASON_CHARS = 300;

/**
 * Code points a URL host may not contain (WHATWG forbidden domain code
 * points), which the host's IDNA step rejects too.
 */
// eslint-disable-next-line no-control-regex
const FORBIDDEN_HOST_CHARS = /[\u0000-\u0020#%,/:<>?@[\\\]^|\u007f]/;

/**
 * True when `raw` is an exact hostname or a `*.` wildcard, as the host's
 * `normalize_tcp_host` accepts it: trimmed, trailing dots dropped, never `*`,
 * no port, scheme, path or percent-encoding, and valid IDNA.
 *
 * @param raw - Host as written in `plugin.toml`.
 * @returns Whether the host would accept it.
 */
function isOwnUserAgentHost(raw: string): boolean {
  const trimmed = raw.trim();
  // A scan, not `/\.+$/`, which backtracks on long runs of dots.
  let end = trimmed.length;
  while (end > 0 && trimmed[end - 1] === ".") end--;
  const pattern = trimmed.slice(0, end);
  const host = pattern.startsWith("*.") ? pattern.slice(2) : pattern;
  if (!host || host === "*") return false;
  return hostnameAscii(host, FORBIDDEN_HOST_CHARS) !== null;
}

/**
 * Forbidden domain code points for a `domains` or `tcp` host: as
 * {@link FORBIDDEN_HOST_CHARS} but without the comma, which only the
 * own-`User-Agent` list refuses (it is a list separator there).
 */
// eslint-disable-next-line no-control-regex
const FORBIDDEN_NAME_CHARS = /[\u0000-\u0020#%/:<>?@[\\\]^|\u007f]/;

/**
 * The ASCII form of a hostname, as the host's IDNA step (`normalize_hostname`)
 * produces it.
 *
 * @param host - Hostname with no port, trailing dot or `*.` prefix.
 * @param forbidden - Code points refused before and after IDNA mapping.
 * @returns The ASCII hostname, or `null` when the host would refuse it.
 */
function hostnameAscii(host: string, forbidden: RegExp): string | null {
  if (!host || forbidden.test(host)) return null;
  // The host checks IDNA only. A URL also parses a last label of digits as
  // IPv4, so a known label is appended to leave that check out.
  // IDNA maps some Unicode forms (a fullwidth comma, say) to these ASCII
  // characters, so the normalized name is checked again.
  try {
    const url = new URL(`http://${host}.example/`).hostname;
    const ascii = url.slice(0, -".example".length);
    if (ascii.length === 0 || forbidden.test(ascii)) return null;
    // Some URL parsers pass an `xn--` label through unchecked; the host's
    // IDNA step requires each to decode to the label it encodes.
    return url.split(".").every(isValidALabel) ? ascii : null;
  } catch {
    return null;
  }
}

/**
 * Validates `[capabilities.network.own_user_agent]` the way the host does:
 * outbound mode, 1 to 32 hosts that are not `*`, and a one-line reason.
 *
 * @param m - Manifest under validation.
 * @throws {Error} When the table is present and malformed.
 */
function validateOwnUserAgent(m: Manifest): void {
  const own = m.capabilities?.network?.own_user_agent;
  if (own === undefined) return;
  const field = "plugin.toml: capabilities.network.own_user_agent";
  const unknown = Object.keys(own).filter((key) => key !== "hosts" && key !== "reason");
  if (unknown.length > 0) {
    throw new Error(`${field}: unknown field \`${unknown[0]}\` (expected hosts, reason)`);
  }
  if (m.capabilities.network.mode !== "outbound") {
    throw new Error(`${field} needs mode = "outbound"`);
  }
  const hosts = Array.isArray(own.hosts) ? own.hosts : [];
  if (hosts.length === 0 || hosts.length > MAX_OWN_USER_AGENT_HOSTS) {
    throw new Error(`${field}.hosts must list between 1 and ${MAX_OWN_USER_AGENT_HOSTS} hosts`);
  }
  for (const host of hosts) {
    if (typeof host !== "string" || !isOwnUserAgentHost(host)) {
      throw new Error(
        `${field}.hosts entry \`${String(host)}\` is not a valid hostname or \`*.\` wildcard (\`*\` is not allowed)`,
      );
    }
  }
  validateConsentReason(field, own.reason);
}

/**
 * The characters the host trims from the ends of a reason: Unicode's
 * White_Space set, as Rust's `str::trim` uses it. `String.prototype.trim`
 * keeps U+0085, which the host drops.
 */
const HOST_SPACE = /[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/;

/**
 * Trims `text` as the host does, one character at a time from each end, so
 * a long run of spaces inside the text costs nothing.
 *
 * @param text - The text to trim.
 * @returns The text without the white space at its ends.
 */
function hostTrim(text: string): string {
  let start = 0;
  let end = text.length;
  while (start < end && HOST_SPACE.test(text.charAt(start))) start += 1;
  while (end > start && HOST_SPACE.test(text.charAt(end - 1))) end -= 1;
  return text.slice(start, end);
}

/**
 * Validates a consent `reason` the way the host does: one line of 1 to
 * {@link MAX_OWN_USER_AGENT_REASON_CHARS} characters.
 *
 * @param field - Table path for the error message.
 * @param raw - The raw value.
 * @throws {Error} When the reason is missing, empty, too long or has a control character.
 */
function validateConsentReason(field: string, raw: unknown): void {
  const reason = typeof raw === "string" ? hostTrim(raw) : "";
  // eslint-disable-next-line no-control-regex
  const hasControl = /[\u0000-\u001f\u007f-\u009f]/.test(reason);
  if (!reason || [...reason].length > MAX_OWN_USER_AGENT_REASON_CHARS || hasControl) {
    throw new Error(
      `${field}.reason must be one line of 1 to ${MAX_OWN_USER_AGENT_REASON_CHARS} characters`,
    );
  }
}

/** Most variables one `[capabilities.host_env]` table may list. */
export const MAX_HOST_ENV_NAMES = 32;

/** Longest `host_env` variable name, in bytes. */
export const MAX_HOST_ENV_NAME_LEN = 64;

/** Most paths one `[capabilities.host_files]` table may list. */
export const MAX_HOST_FILE_PATHS = 8;

/** Longest `host_files` path, in bytes. */
export const MAX_HOST_FILE_PATH_LEN = 200;

/** Variable-name prefix a `host_env` entry may never start with. */
export const RESERVED_HOST_ENV_PREFIX = "BOOKCLERK_";

/** Prefix of the host variables that carry `host_env` values. */
export const HOST_ENV_PLUGIN_PREFIX = "BOOKCLERK_PLUGIN_";

/**
 * The host variable that carries `name` for plugin `pluginId`.
 *
 * @param pluginId - The manifest `id`.
 * @param name - A `[capabilities.host_env].names` entry.
 * @returns `BOOKCLERK_PLUGIN_<ID>__<NAME>` with the id upper-cased.
 */
export function hostEnvVariable(pluginId: string, name: string): string {
  return `${HOST_ENV_PLUGIN_PREFIX}${pluginId.toUpperCase()}__${name}`;
}

/**
 * True when `name` may be listed in `[capabilities.host_env]`.
 *
 * @param name - Variable name as written in `plugin.toml`.
 * @returns Whether it is `[A-Z_][A-Z0-9_]*`, at most 64 bytes, and not under `BOOKCLERK_`.
 */
export function isValidHostEnvName(name: string): boolean {
  return (
    name.length > 0 &&
    name.length <= MAX_HOST_ENV_NAME_LEN &&
    /^[A-Z_][A-Z0-9_]*$/.test(name) &&
    !name.startsWith(RESERVED_HOST_ENV_PREFIX)
  );
}

/** Named folders a `host_files` path may start with. */
export const HOST_PATH_ROOTS = [
  "xdg-config",
  "xdg-data",
  "xdg-cache",
  "xdg-documents",
  "xdg-download",
  "xdg-music",
] as const;

/** System folders on Linux and macOS no plugin may read (Flatpak's reserved paths, plus macOS's). */
export const PROTECTED_UNIX_PATHS = [
  "/bin",
  "/sbin",
  "/lib",
  "/lib32",
  "/lib64",
  "/libx32",
  "/usr",
  "/boot",
  "/etc",
  "/root",
  "/proc",
  "/sys",
  "/dev",
  "/run",
  "/var",
  "/app",
  "/efi",
  "/System",
  "/Library",
  "/private",
  "/cores",
] as const;

/** Folders inside {@link PROTECTED_UNIX_PATHS} that stay readable (removable media, immutable distributions' `/var` user data). */
export const UNPROTECTED_UNIX_HOLES = [
  "/run/media",
  "/var/home",
  "/var/mnt",
  "/var/media",
] as const;

/** Folders on a Windows drive no plugin may read, compared without case. */
export const PROTECTED_WINDOWS_PATHS = [
  "Windows",
  "Program Files",
  "Program Files (x86)",
  "ProgramData",
  "System Volume Information",
  "$Recycle.Bin",
  "Recovery",
] as const;

/** Files and folders under the home folder no plugin may read: other programs' keys, sign-ins and browser profiles. */
export const PROTECTED_HOME_PATHS = [
  ".ssh",
  ".gnupg",
  ".pki",
  ".password-store",
  ".local/share/keyrings",
  "Library/Keychains",
  ".kube",
  ".docker/config.json",
  ".netrc",
  "_netrc",
  ".git-credentials",
  ".config/git/credentials",
  ".config/gh",
  ".config/gcloud",
  "AppData/Roaming/gcloud",
  ".azure",
  ".mozilla",
  ".config/google-chrome",
  ".config/chromium",
  ".config/BraveSoftware",
  ".config/microsoft-edge",
  "Library/Application Support/Firefox",
  "Library/Application Support/Google/Chrome",
  "Library/Application Support/Chromium",
  "Library/Application Support/BraveSoftware",
  "Library/Application Support/Microsoft Edge",
  "Library/Safari",
  "Library/Cookies",
  "AppData/Roaming/Mozilla",
  "AppData/Local/Google/Chrome",
  "AppData/Local/Chromium",
  "AppData/Local/BraveSoftware",
  "AppData/Local/Microsoft/Edge",
] as const;

/**
 * Whether `parts` starts with the `/`-separated parts of `prefix`.
 *
 * @param parts - Path parts.
 * @param prefix - A protected path, without its leading `/`.
 * @param ignoreCase - Compare ASCII without case (Windows).
 * @returns `true` when it does.
 */
function startsWithParts(parts: string[], prefix: string, ignoreCase: boolean): boolean {
  const wanted = prefix.split("/");
  return (
    wanted.length <= parts.length &&
    wanted.every((want, i) =>
      ignoreCase ? want.toLowerCase() === (parts[i] ?? "").toLowerCase() : want === parts[i],
    )
  );
}

/** Where the user's folders usually are in the home folder, on every operating system. */
const USER_FOLDERS: Readonly<Record<string, readonly string[]>> = {
  "xdg-config": [".config", "Library/Application Support", "AppData/Roaming"],
  "xdg-data": [".local/share", "Library/Application Support", "AppData/Roaming"],
  "xdg-cache": [".cache", "Library/Caches", "AppData/Local"],
};

/**
 * The {@link PROTECTED_HOME_PATHS} that the user folder `root` also reaches, as paths inside it:
 * they stay protected where the user moved the folder (`XDG_CONFIG_HOME`).
 *
 * @param root - One of the host path roots, such as `xdg-config`.
 * @returns The paths relative to `root`; none for a folder that holds no protected one.
 */
function protectedIn(root: string): string[] {
  const usual = USER_FOLDERS[root] ?? [];
  return PROTECTED_HOME_PATHS.flatMap((path) =>
    usual
      .filter((folder) => path.startsWith(`${folder}/`))
      .map((folder) => path.slice(folder.length + 1)),
  );
}

/**
 * True when `path` may be listed in `[capabilities.host_files]`: `~/<path>`,
 * one of {@link HOST_PATH_ROOTS} optionally followed by `/<path>`, `/<path>` or
 * `C:/<path>`, with no empty, `.` or `..` part and no backslash, colon or
 * control character, at most 200 bytes, and not naming a protected folder.
 *
 * @param path - Path as written in `plugin.toml`.
 * @returns Whether a host may read it.
 */
export function isValidHostFilePath(path: string): boolean {
  if (new TextEncoder().encode(path).length > MAX_HOST_FILE_PATH_LEN) return false;
  let kind: "home" | "unix" | "drive" | "named";
  let root = "";
  let rest: string | undefined;
  if (path.startsWith("~/")) {
    kind = "home";
    rest = path.slice(2);
  } else if (path.startsWith("/")) {
    kind = "unix";
    rest = path.slice(1);
  } else if (/^[A-Za-z]:\//.test(path)) {
    kind = "drive";
    rest = path.slice(3);
  } else {
    const slash = path.indexOf("/");
    const word = slash < 0 ? path : path.slice(0, slash);
    if (!(HOST_PATH_ROOTS as readonly string[]).includes(word)) return false;
    kind = "named";
    root = word;
    rest = slash < 0 ? undefined : path.slice(slash + 1);
  }
  const parts = rest === undefined ? [] : rest.split("/");
  const partOk = (part: string): boolean =>
    // eslint-disable-next-line no-control-regex
    part !== "" && part !== "." && part !== ".." && !/[\\:\u0000-\u001f\u007f-\u009f]/.test(part);
  if (!parts.every(partOk)) return false;
  if (kind !== "named" && parts.length === 0) return false;
  const inside = (list: readonly string[], ignoreCase = false): boolean =>
    list.some((p) => startsWithParts(parts, p.replace(/^\//, ""), ignoreCase));
  switch (kind) {
    case "home":
      return !inside(PROTECTED_HOME_PATHS);
    case "unix":
      return !(inside(PROTECTED_UNIX_PATHS) && !inside(UNPROTECTED_UNIX_HOLES));
    case "drive":
      return !inside(PROTECTED_WINDOWS_PATHS, true);
    case "named":
      return !inside(protectedIn(root));
  }
}

/** What a valid `host_files` path looks like, for the error message. */
const HOST_FILE_RULE =
  "`~/<path>`, an `xdg-config`, `xdg-data`, `xdg-cache`, `xdg-documents`, `xdg-download` " +
  "or `xdg-music` folder, `/<path>` or `C:/<path>`, with no empty, `.` or `..` part, at most " +
  `${MAX_HOST_FILE_PATH_LEN} bytes, and not inside a protected system folder`;

/**
 * Validates one of `[capabilities.host_env]`, `[capabilities.host_files]` and
 * `[capabilities.media_hosts]`.
 *
 * @param src - The table, when present.
 * @param table - `host_env`, `host_files` or `media_hosts`.
 * @param key - The list key, `names`, `paths` or `hosts`.
 * @param limit - Most entries the list may hold.
 * @param valid - Predicate for one entry.
 * @param rule - What a valid entry looks like, for the error message.
 * @throws {Error} When the table is present and malformed.
 */
function validateHostList(
  src: Record<string, unknown> | undefined,
  table: string,
  key: "names" | "paths" | "hosts",
  limit: number,
  valid: (entry: string) => boolean,
  rule: string,
): void {
  if (src === undefined) return;
  const field = `plugin.toml: capabilities.${table}`;
  const unknown = Object.keys(src).filter((k) => k !== key && k !== "reason");
  if (unknown.length > 0) {
    throw new Error(`${field}: unknown field \`${unknown[0]}\` (expected ${key}, reason)`);
  }
  const entries = Array.isArray(src[key]) ? (src[key] as unknown[]) : [];
  const noun = key === "names" ? "variables" : key;
  if (entries.length === 0 || entries.length > limit) {
    throw new Error(`${field}.${key} must list between 1 and ${limit} ${noun}`);
  }
  const seen = new Set<string>();
  for (const entry of entries) {
    if (typeof entry !== "string" || !valid(entry)) {
      throw new Error(`${field}.${key} entry \`${String(entry)}\` must be ${rule}`);
    }
    if (seen.has(entry)) throw new Error(`${field}.${key} lists \`${entry}\` more than once`);
    seen.add(entry);
  }
  validateConsentReason(field, src.reason);
}

/**
 * Validates `[capabilities.host_env]`, `[capabilities.host_files]` and
 * `[capabilities.media_hosts]` the way the host does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} When any of the tables is present and malformed.
 */
function validateHostGrants(m: Manifest): void {
  validateHostList(
    m.capabilities?.host_env as Record<string, unknown> | undefined,
    "host_env",
    "names",
    MAX_HOST_ENV_NAMES,
    isValidHostEnvName,
    `\`[A-Z_][A-Z0-9_]*\`, at most ${MAX_HOST_ENV_NAME_LEN} bytes, and not start with \`${RESERVED_HOST_ENV_PREFIX}\``,
  );
  validateHostList(
    m.capabilities?.host_files as Record<string, unknown> | undefined,
    "host_files",
    "paths",
    MAX_HOST_FILE_PATHS,
    isValidHostFilePath,
    HOST_FILE_RULE,
  );
  validateHostList(
    m.capabilities?.media_hosts as Record<string, unknown> | undefined,
    "media_hosts",
    "hosts",
    MAX_MEDIA_HOSTS,
    isOwnUserAgentHost,
    "a hostname or `*.` wildcard (`*` is not allowed)",
  );
  validateGpu(m);
}

/**
 * Validates `[capabilities.gpu]` the way the host does: only a native
 * plugin may ask for a graphics card, and it says why in one line.
 *
 * @param m - Manifest under validation.
 * @throws {Error} When the table is present on a workerd plugin, holds a
 *   key other than `reason`, or its reason is malformed.
 */
function validateGpu(m: Manifest): void {
  const gpu = m.capabilities?.gpu as Record<string, unknown> | undefined;
  if (gpu === undefined) return;
  const field = "plugin.toml: capabilities.gpu";
  if ((m.runtime ?? "native") !== "native") {
    throw new Error(
      `${field} needs runtime = "native"; a workerd plugin cannot use a graphics card`,
    );
  }
  if (typeof gpu !== "object" || gpu === null || Array.isArray(gpu)) {
    throw new Error(`${field} must be a table`);
  }
  for (const key of Object.keys(gpu).sort()) {
    if (key !== "reason") {
      throw new Error(`${field}: unknown field \`${key}\` (expected reason)`);
    }
  }
  validateConsentReason(field, gpu.reason);
}

/**
 * Refuses an `entrypoints` name the host does not know.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first unknown entrypoint.
 */
function validateEntrypointNames(m: Manifest): void {
  for (const entrypoint of m.entrypoints ?? []) {
    if (!(ENTRYPOINT_NAMES as readonly string[]).includes(entrypoint)) {
      throw new Error(
        `plugin.toml: unknown entrypoint \`${entrypoint}\` (expected one of ${ENTRYPOINT_NAMES.join(", ")})`,
      );
    }
  }
}

/**
 * Validates the exported surface: the "declare at least one entrypoint or
 * trigger" rule, then duplicate entrypoints.
 *
 * @param m - Manifest under validation.
 * @throws {Error} When the surface is empty or an entrypoint repeats.
 */
function validateSurface(m: Manifest): void {
  const entrypoints = m.entrypoints ?? [];
  if (
    entrypoints.length === 0 &&
    (m.events?.consumers ?? []).length === 0 &&
    (m.queues?.consumers ?? []).length === 0 &&
    (m.triggers?.jobs ?? []).length === 0 &&
    (m.triggers?.crons ?? []).length === 0
  ) {
    throw new Error(
      "plugin.toml: declare at least one of `entrypoints`, `[[events.consumers]]`, `[[queues.consumers]]`, `[triggers].jobs`, or `[triggers].crons`",
    );
  }
  const seen = new Set<string>();
  for (const entrypoint of entrypoints) {
    if (seen.has(entrypoint)) {
      throw new Error(`plugin.toml: entrypoints entry \`${entrypoint}\` is duplicated`);
    }
    seen.add(entrypoint);
  }
}

/** One `[[metrics.datasets]]` row. */
export interface MetricsDatasetToml {
  /** Binding name exposed on `env` (`[A-Z][A-Z0-9_]*`). */
  binding?: string;
  /** Dataset name, the metric prefix (`[a-z][a-z0-9_]*`). */
  dataset?: string;
  /** Attribute names of `blob1` onwards. */
  blobs?: string[];
  /** What `double1` onwards mean. */
  doubles?: Array<{
    /** Metric name suffix (`[a-z][a-z0-9_]*`). */
    name?: string;
    /** `sum` (default), `histogram`, `last_value` or `max`. */
    aggregation?: string;
    /** UCUM unit such as `By` or `{download}`; empty for none. */
    unit?: string;
  }>;
}

/** Most `[[metrics.datasets]]` rows one plugin may declare. */
const MAX_METRICS_DATASETS = 8;
/** Most blob names or doubles one dataset row declares. */
const MAX_DATASET_FIELDS = 20;
/** Longest dataset, blob or double name, in bytes. */
const MAX_DATASET_NAME_LEN = 63;
/** Longest double unit, in bytes. */
const MAX_DATASET_UNIT_LEN = 31;
/** Aggregations a dataset double may name. */
const DATASET_AGGREGATIONS = new Set(["sum", "histogram", "last_value", "max"]);

/**
 * Whether `name` is a dataset, blob or double name.
 *
 * @param name - Candidate name.
 * @returns True for `[a-z][a-z0-9_]*` of at most 63 bytes.
 */
function isDatasetName(name: unknown): boolean {
  return (
    typeof name === "string" &&
    name.length <= MAX_DATASET_NAME_LEN &&
    /^[a-z][a-z0-9_]*$/.test(name)
  );
}

/**
 * Validates the `[[metrics.datasets]]` rows as the host does; their binding
 * names are checked with the other bindings.
 *
 * @param m - Manifest under validation.
 * @throws {Error} For an unknown key, too many rows, blobs or doubles, a bad
 *   or repeated name, a reserved double name, an unknown aggregation or a bad
 *   unit.
 */
function validateMetricsDatasets(m: Manifest): void {
  const metrics = m.metrics as Record<string, unknown> | undefined;
  if (metrics === undefined) return;
  for (const key of Object.keys(metrics)) {
    if (key !== "datasets")
      throw new Error(`plugin.toml: \`[metrics]\` has unknown key \`${key}\``);
  }
  const datasets = m.metrics?.datasets ?? [];
  if (datasets.length > MAX_METRICS_DATASETS) {
    throw new Error(
      `plugin.toml: [[metrics.datasets]] lists ${datasets.length} datasets; max is ${MAX_METRICS_DATASETS}`,
    );
  }
  const names = new Set<string>();
  for (const [index, row] of datasets.entries()) {
    const at = `plugin.toml: [metrics.datasets][${index}]`;
    for (const key of Object.keys(row)) {
      if (!["binding", "dataset", "blobs", "doubles"].includes(key)) {
        throw new Error(`${at} has unknown key \`${key}\``);
      }
    }
    if (!isDatasetName(row.dataset)) {
      throw new Error(
        `${at} dataset must be \`[a-z][a-z0-9_]*\` and at most ${MAX_DATASET_NAME_LEN} chars`,
      );
    }
    if (names.has(String(row.dataset))) throw new Error(`${at} dataset is duplicated`);
    names.add(String(row.dataset));
    const blobs = row.blobs ?? [];
    const doubles = row.doubles ?? [];
    if (blobs.length > MAX_DATASET_FIELDS) {
      throw new Error(`${at} names ${blobs.length} blobs; max is ${MAX_DATASET_FIELDS}`);
    }
    if (doubles.length > MAX_DATASET_FIELDS) {
      throw new Error(`${at} declares ${doubles.length} doubles; max is ${MAX_DATASET_FIELDS}`);
    }
    const seenBlobs = new Set<string>();
    for (const blob of blobs) {
      if (!isDatasetName(blob)) {
        throw new Error(
          `${at} blob names must be \`[a-z][a-z0-9_]*\` and at most ${MAX_DATASET_NAME_LEN} chars`,
        );
      }
      if (seenBlobs.has(blob)) throw new Error(`${at} names a blob twice`);
      seenBlobs.add(blob);
    }
    const seenDoubles = new Set<string>();
    for (const double of doubles) {
      for (const key of Object.keys(double)) {
        if (!["name", "aggregation", "unit"].includes(key)) {
          throw new Error(`${at} double has unknown key \`${key}\``);
        }
      }
      if (!isDatasetName(double.name)) {
        throw new Error(
          `${at} double names must be \`[a-z][a-z0-9_]*\` and at most ${MAX_DATASET_NAME_LEN} chars`,
        );
      }
      if (double.name === "data_points") {
        throw new Error(
          `${at} double name \`data_points\` is reserved for the host's point counter`,
        );
      }
      if (/^double[0-9]+$/.test(String(double.name))) {
        throw new Error(
          `${at} double name \`${String(double.name)}\` is reserved for undeclared doubles`,
        );
      }
      if (seenDoubles.has(String(double.name))) throw new Error(`${at} names a double twice`);
      seenDoubles.add(String(double.name));
      if (double.aggregation !== undefined && !DATASET_AGGREGATIONS.has(double.aggregation)) {
        throw new Error(`${at} double aggregation must be one of sum, histogram, last_value, max`);
      }
      const unit = double.unit ?? "";
      if (
        typeof unit !== "string" ||
        unit.length > MAX_DATASET_UNIT_LEN ||
        !/^[!-~]*$/.test(unit)
      ) {
        throw new Error(
          `${at} double units must be printable ASCII of at most ${MAX_DATASET_UNIT_LEN} chars`,
        );
      }
    }
  }
}

/** Most `[[databases]]` bindings one plugin may declare. */
const MAX_DATABASE_BINDINGS = 8;
/** Most `[[buckets]]` bindings one plugin may declare. */
const MAX_BUCKET_BINDINGS = 8;

/**
 * Validates `[[databases]]` and every named `env` binding: grammar, reserved
 * names and collisions, as the host does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad or colliding binding by its row.
 */
function validateBindings(m: Manifest): void {
  const databases = m.databases ?? [];
  if (databases.length > MAX_DATABASE_BINDINGS) {
    throw new Error(
      `plugin.toml: [[databases]] lists ${databases.length} bindings; max is ${MAX_DATABASE_BINDINGS}`,
    );
  }
  const buckets = m.buckets ?? [];
  if (buckets.length > MAX_BUCKET_BINDINGS) {
    throw new Error(
      `plugin.toml: [[buckets]] lists ${buckets.length} bindings; max is ${MAX_BUCKET_BINDINGS}`,
    );
  }
  validateMetricsDatasets(m);
  const bindings = new Set<string>();
  for (const db of databases) {
    const name = String(db.binding ?? "");
    if (!/^[A-Z][A-Z0-9_]*$/.test(name) || name.length > 32) {
      throw new Error(
        `plugin.toml: [[databases]] binding \`${name}\` must be \`[A-Z][A-Z0-9_]*\` and at most 32 chars`,
      );
    }
    if (name === "NETWORK") {
      throw new Error(
        "plugin.toml: [[databases]] binding `NETWORK` is reserved for the network grant",
      );
    }
    if (name === "HOST_ENV" || name === "HOST_FILES") {
      throw new Error(
        `plugin.toml: [[databases]] binding \`${name}\` is reserved for the host grants`,
      );
    }
    if (bindings.has(name)) {
      throw new Error(`plugin.toml: [[databases]] binding \`${name}\` is duplicated`);
    }
    bindings.add(name);
  }
  // Names a KV namespace or queue producer may not take even when the table
  // that defaults to it is absent.
  const reserved = new Set(["CONFIG", "SECRETS", "EVENTS", "WORK_FS", "OAUTH"]);
  // Row index, not the binding text. The text can be an oauth name, and an
  // error that includes it is logged as clear text.
  const named: Array<[string, string, number]> = [];
  if (m.secrets) named.push(["secrets", m.secrets.binding || "SECRETS", 0]);
  if (m.work_fs && m.runtime === "workerd") {
    throw new Error(
      "plugin.toml: [work_fs] is not available to a workerd plugin: the host has no file store " +
        "to hand it. Use [[buckets]] for files and [[databases]] or [[kv_namespaces]] for state",
    );
  }
  if (m.work_fs) named.push(["work_fs", m.work_fs.binding || "WORK_FS", 0]);
  if (m.oauth) named.push(["oauth", m.oauth.binding || "OAUTH", 0]);
  if (m.sockets) named.push(["sockets", m.sockets.binding || "SOCKETS", 0]);
  if ((m.notifications?.types ?? []).length > 0) {
    named.push(["notifications", "NOTIFY", 0]);
  } else if ((m.notifier?.delivery_reports ?? []).length > 0) {
    named.push(["notifier.delivery_reports", "NOTIFY", 0]);
  }
  if ((m.ai?.calls ?? []).length > 0) named.push(["ai", "AI", 0]);
  for (const binding of [...SPLIT_BINDINGS, "patrons"] as const) {
    if (Object.keys(m.bindings?.[binding] ?? {}).length > 0) {
      named.push([`bindings.${binding}`, binding.toUpperCase(), 0]);
    }
  }
  if ((m.webhooks ?? []).length > 0) named.push(["webhooks", "WEBHOOKS", 0]);
  for (const [index, kv] of (m.kv_namespaces ?? []).entries()) {
    named.push(["kv_namespaces", kv.binding || "KV", index]);
  }
  for (const [index, bucket] of buckets.entries()) {
    named.push(["buckets", String(bucket.binding ?? ""), index]);
  }
  for (const [index, dataset] of (m.metrics?.datasets ?? []).entries()) {
    named.push(["metrics.datasets", String(dataset.binding ?? ""), index]);
  }
  for (const [index, producer] of (m.events?.producers ?? []).entries()) {
    named.push(["events.producers", producer.binding || "EVENTS", index]);
  }
  for (const [index, producer] of (m.queues?.producers ?? []).entries()) {
    named.push(["queues.producers", String(producer.binding ?? ""), index]);
  }
  for (const [table, name, index] of named) {
    if (!/^[A-Z][A-Z0-9_]*$/.test(name) || name.length > 32) {
      throw new Error(`plugin.toml: [${table}][${index}] binding must be \`[A-Z][A-Z0-9_]*\``);
    }
    if (
      (table === "kv_namespaces" ||
        table === "buckets" ||
        table === "metrics.datasets" ||
        table === "queues.producers") &&
      reserved.has(name)
    ) {
      throw new Error(`plugin.toml: [${table}][${index}] binding collides with another binding`);
    }
    if (
      // `ORIGIN` is the relay ingress binding, installed over any bucket of that name.
      (table === "buckets" && name === "ORIGIN") ||
      name === "CONFIG" ||
      name === "NETWORK" ||
      name === "HOST_ENV" ||
      name === "HOST_FILES" ||
      bindings.has(name)
    ) {
      throw new Error(`plugin.toml: [${table}][${index}] binding collides with another binding`);
    }
  }
  for (const [table, name, index] of named) {
    if (table === "events.producers") continue;
    if (bindings.has(name)) {
      throw new Error(`plugin.toml: [${table}][${index}] binding collides with another binding`);
    }
    bindings.add(name);
  }
  // Producers may share one publisher binding, but `env.SOCKETS` is its own
  // property and cannot take a publisher's name, nor `EVENTS`, which the
  // generated `Env` always carries when the plugin publishes.
  const socketsName = named.find(([table]) => table === "sockets")?.[1];
  const producerNames = named
    .filter(([table]) => table === "events.producers")
    .map(([, name]) => name);
  if (
    socketsName !== undefined &&
    producerNames.length > 0 &&
    (socketsName === "EVENTS" || producerNames.includes(socketsName))
  ) {
    throw new Error("plugin.toml: [sockets][0] binding collides with another binding");
  }
}

/**
 * Validates `[triggers]`: crons only on integration plugins, the cron list
 * shape, and snake_case job types.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad trigger.
 */
function validateTriggers(m: Manifest): void {
  const entrypoints = (m.entrypoints ?? []) as readonly string[];
  const crons = m.triggers?.crons ?? [];
  const schedules = decodeCrons(crons);
  if (schedules.length > 0) {
    // Crons fire only on integration deployments.
    for (const registry of ["storefront", "storage", "databaseAdapter", "ingress"]) {
      if (entrypoints.includes(registry)) {
        throw new Error(
          `plugin.toml: \`[triggers].crons\` cannot be combined with the \`${registry}\` entrypoint; put the schedule in a separate integration plugin`,
        );
      }
    }
  }
  cronListError(schedules);
  for (const [i, job] of (m.triggers?.jobs ?? []).entries()) {
    if (typeof job !== "string" || !EVENT_TYPE_RE.test(job)) {
      throw new Error(
        `plugin.toml: triggers.jobs[${i}] \`${String(job)}\` must be snake_case \`[a-z][a-z0-9_]*\``,
      );
    }
  }
}

/**
 * The top-level payload keys of an event that say who it is about.
 *
 * @param type - The event's type.
 * @returns The keys a plugin without the event's identity receives it without.
 */
function eventIdentityFields(type: string): readonly string[] {
  if (!HOST_EVENT_TYPES.has(type)) return ["identity"];
  if (type === "progress_synced") return ["identityIds"];
  if (type.startsWith("book_")) return ["accountId"];
  if (type.startsWith("holding_")) return ["holder", "holdingId"];
  if (type.startsWith("wishlist_")) return ["identityId", "userId"];
  if (type.startsWith("follow_")) return ["subjectKey"];
  if (type.startsWith("edition_") || type === "ingest_batch_finished") return [];
  return ["userId"];
}

/** Host events that never name anyone, so asking for `identity` is a mistake. */
const EVENTS_WITHOUT_IDENTITY: ReadonlySet<string> = new Set(["edition_linked", "edition_updated"]);

/** Most publishers one `[[events.consumers]]` row may name in `from`. */
export const MAX_EVENT_PUBLISHERS = 16;

/** Longest plugin key a `from` list may name, in bytes. */
export const MAX_PUBLISHER_KEY_BYTES = 512;

/**
 * Whether `key` has the shape of a plugin key: a known scheme, and for a
 * registry package the index and the package name.
 *
 * @param key - The `from` entry.
 * @returns `true` for a key the host accepts.
 */
function isPublisherKey(key: string): boolean {
  if (key.length > MAX_PUBLISHER_KEY_BYTES || !/^[!-~]+$/.test(key)) {
    return false;
  }
  return (
    /^(?:platform|path):[^#]+$/.test(key) || /^(?:cargo|npm|pypi|registry):[^#]+#.+$/.test(key)
  );
}

/**
 * A string as the host writes it in messages (`str::escape_default`):
 * quotes and backslashes escaped, everything outside printable ASCII as an
 * escape.
 *
 * @param text - The text.
 * @returns The escaped text.
 */
function escapeDefault(text: string): string {
  const short: Record<string, string> = { "\t": "\\t", "\r": "\\r", "\n": "\\n" };
  return [...text]
    .map((ch) => {
      if (`'"\\`.includes(ch)) return `\\${ch}`;
      if (/^[ -~]$/.test(ch)) return ch;
      return short[ch] ?? `\\u{${(ch.codePointAt(0) ?? 0).toString(16)}}`;
    })
    .join("");
}

/**
 * Validates the consent `required` and `reason` of an event row.
 *
 * @param field - Table path for the error message.
 * @param row - The row, or its `identity` table.
 * @throws {Error} When a required row has no reason, or a value is malformed.
 */
function validateScopeReason(field: string, row: IdentityRequestToml): void {
  if (row.required !== undefined && typeof row.required !== "boolean") {
    throw new Error(`${field}.required must be a boolean`);
  }
  if (row.reason !== undefined) {
    validateConsentReason(field, row.reason);
  } else if (row.required) {
    throw new Error(`${field} is required, so it needs a reason`);
  }
}

/**
 * Validates one `[bindings]` row.
 *
 * @param part - What the row may ask for.
 * @param value - The row.
 * @throws {Error} Naming the first bad field.
 */
function validateBindingRow(part: BindingPart, value: unknown): void {
  const { area, writable, identity } = part;
  const field = `plugin.toml: bindings.${area}`;
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error(`${field} must be a table`);
  }
  const row = value as Partial<IdentityBindingRowToml>;
  const known = ["access", "required", "reason", ...(identity ? ["identity"] : [])];
  const unknown = Object.keys(row).find((key) => !known.includes(key));
  if (unknown !== undefined) {
    throw new Error(`${field} has an unknown field \`${unknown}\``);
  }
  const access: unknown = row.access;
  if (
    !Array.isArray(access) ||
    access.length === 0 ||
    access.some((kind) => kind !== "read" && kind !== "write") ||
    new Set(access).size !== access.length
  ) {
    throw new Error(`${field}.access must list \`read\`, \`write\` or both, each once`);
  }
  if (access.includes("write") && !writable) {
    throw new Error(`${field}.access can only list \`read\``);
  }
  validateScopeReason(field, row);
  if (row.identity === undefined) return;
  if (typeof row.identity !== "object" || row.identity === null || Array.isArray(row.identity)) {
    throw new Error(`${field}.identity must be a table`);
  }
  const extra = Object.keys(row.identity).find((key) => key !== "required" && key !== "reason");
  if (extra !== undefined) {
    throw new Error(`${field}.identity has an unknown field \`${extra}\``);
  }
  if (!access.includes("read")) {
    throw new Error(
      `${field}.identity is about what \`read\` looks up, and access does not list it`,
    );
  }
  validateScopeReason(`${field}.identity`, row.identity);
}

/**
 * Validates the `[bindings]` rows as the host does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad row.
 */
function validateBindingRows(m: Manifest): void {
  const table = "plugin.toml: bindings";
  const bindings: unknown = m.bindings;
  if (bindings === undefined) return;
  const isTable = (value: unknown): value is Record<string, unknown> =>
    typeof value === "object" && value !== null && !Array.isArray(value);
  if (!isTable(bindings)) throw new Error(`${table} must be a table`);
  const split: readonly string[] = SPLIT_BINDINGS;
  const other = Object.keys(bindings).find((key) => !split.includes(key) && key !== "patrons");
  if (other !== undefined) throw new Error(`${table} has an unknown field \`${other}\``);
  for (const binding of split) {
    const rows = bindings[binding] ?? {};
    if (!isTable(rows)) throw new Error(`${table}.${binding} must be a table`);
    const unknown = Object.keys(rows).find(
      (key) => !BINDING_PARTS.some(({ area }) => area === `${binding}.${key}`),
    );
    if (unknown !== undefined) {
      throw new Error(`${table}.${binding} has an unknown field \`${unknown}\``);
    }
  }
  const rows = new Map<string, unknown>(bindingRows(m).map(({ area, row }) => [area, row]));
  for (const part of BINDING_PARTS) {
    if (rows.has(part.area)) validateBindingRow(part, rows.get(part.area));
  }
}

/** Longest `name` of a kind of link code, in Unicode scalar values. */
export const MAX_LINK_CODE_NAME_CHARS = 40;

/** Longest `hint` of a kind of link code, in Unicode scalar values. */
export const MAX_LINK_CODE_HINT_CHARS = 200;

/**
 * Validates `[link_codes]` as the host does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad field.
 */
function validateLinkCodes(m: Manifest): void {
  const table = "plugin.toml: link_codes";
  const codes: unknown = m.link_codes;
  if (codes === undefined) return;
  const fields = (field: string, value: unknown, known: string[]): Record<string, unknown> => {
    if (typeof value !== "object" || value === null || Array.isArray(value)) {
      throw new Error(`${field} must be a table`);
    }
    const unknown = Object.keys(value).find((key) => !known.includes(key));
    if (unknown !== undefined) throw new Error(`${field} has an unknown field \`${unknown}\``);
    return value as Record<string, unknown>;
  };
  const { queue, ...kinds } = fields(table, codes, ["queue", "patron", "library"]);
  if (typeof queue !== "string") throw new Error(`${table}.queue must be a string`);
  if (!(m.queues?.consumers ?? []).some((consumer) => consumer.queue === queue)) {
    throw new Error(`${table}.queue \`${queue}\` must be one of the plugin's [[queues.consumers]]`);
  }
  if (!m.bindings?.patrons?.access.includes("write")) {
    throw new Error(`${table} needs \`[bindings.patrons]\` with \`write\` in \`access\``);
  }
  if (Object.keys(kinds).length === 0) {
    throw new Error(`${table} needs \`[link_codes.patron]\` or \`[link_codes.library]\``);
  }
  for (const kind of ["patron", "library"]) {
    if (kinds[kind] === undefined) continue;
    const row = fields(`${table}.${kind}`, kinds[kind], ["name", "hint"]);
    for (const [key, max] of [
      ["name", MAX_LINK_CODE_NAME_CHARS],
      ["hint", MAX_LINK_CODE_HINT_CHARS],
    ] as const) {
      const text = row[key];
      if (
        typeof text !== "string" ||
        !text.trim() ||
        [...text].length > max ||
        // eslint-disable-next-line no-control-regex
        /[\u0000-\u001f\u007f-\u009f]/.test(text)
      ) {
        throw new Error(`${table}.${kind}.${key} must be one line of 1 to ${max} characters`);
      }
    }
  }
}

/**
 * The scopes the `[bindings]` rows ask for, each once with whether its row
 * is required; asking who entries belong to is not among them.
 *
 * @param m - A validated manifest.
 * @returns Scope names such as `activity.wishlist:write`, in manifest order.
 */
export function bindingScopes(m: Manifest): Array<{ scope: string; required: boolean }> {
  return bindingRows(m).flatMap(({ area, row }) =>
    (["read", "write"] as const)
      .filter((access) => row.access.includes(access))
      .map((access) => ({ scope: `${area}:${access}`, required: row.required === true })),
  );
}

/**
 * Whether the manifest asks for more than one thing in `[events]` and
 * `[bindings]` and says it cannot run without any of them, which leaves an
 * Administrator nothing to turn down.
 *
 * @param m - A validated manifest.
 * @returns `true` when `check` should warn.
 */
export function requiresEveryScope(m: Manifest): boolean {
  const rows = [
    ...(m.events?.consumers ?? []).flatMap((row) => (row.identity ? [row, row.identity] : [row])),
    ...(m.events?.producers ?? []),
    ...bindingScopes(m),
    ...bindingRows(m).flatMap(({ row }) => row.identity ?? []),
  ];
  return rows.length > 1 && rows.every((row) => row.required === true);
}

/**
 * Validates the consent fields of one `[[events.consumers]]` row.
 *
 * @param field - Table path for the error message.
 * @param type - The row's event type.
 * @param consumer - The row.
 * @throws {Error} Naming the first bad field.
 */
function validateEventScopeFields(field: string, type: string, consumer: EventConsumerToml): void {
  validateScopeReason(field, consumer);
  const identity: unknown = consumer.identity;
  if (identity !== undefined) {
    if (typeof identity !== "object" || identity === null || Array.isArray(identity)) {
      throw new Error(`${field}.identity must be a table`);
    }
    const unknown = Object.keys(identity).find((key) => key !== "required" && key !== "reason");
    if (unknown !== undefined) {
      throw new Error(`${field}.identity has an unknown field \`${unknown}\``);
    }
    validateScopeReason(`${field}.identity`, identity);
    if (EVENTS_WITHOUT_IDENTITY.has(type)) {
      throw new Error(`${field}.identity: \`${type}\` never names anyone`);
    }
  } else {
    const filter: unknown = consumer.filter;
    if (typeof filter === "object" && filter !== null) {
      const named = eventIdentityFields(type).find((key) => Object.hasOwn(filter, key));
      if (named !== undefined) {
        throw new Error(
          `${field}.filter: \`${named}\` says who the event is about, so the row needs \`identity\``,
        );
      }
    }
  }
  const from: unknown = consumer.from ?? [];
  if (!Array.isArray(from)) {
    throw new Error(`${field}.from must be a list of plugin keys`);
  }
  if (from.length === 0) {
    return;
  }
  if (HOST_EVENT_TYPES.has(type)) {
    throw new Error(
      `${field}.from is only for events plugins publish; the host publishes \`${type}\``,
    );
  }
  if (from.length > MAX_EVENT_PUBLISHERS) {
    throw new Error(`${field}.from must list at most ${MAX_EVENT_PUBLISHERS} plugins`);
  }
  const seen = new Set<string>();
  for (const entry of from as unknown[]) {
    const key = String(entry);
    if (typeof entry !== "string" || !isPublisherKey(key)) {
      throw new Error(
        `${field}.from: \`${escapeDefault(key)}\` is not a plugin key such as ` +
          "`platform:bookclerk/source-chirp`",
      );
    }
    if (seen.has(key)) {
      throw new Error(`${field}.from lists \`${key}\` more than once`);
    }
    seen.add(key);
  }
}

/**
 * Validates `[[events.consumers]]` and `[[events.producers]]` as the host does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad consumer or producer row.
 */
function validateEventTables(m: Manifest): void {
  for (const [i, consumer] of (m.events?.consumers ?? []).entries()) {
    const type = typeof consumer.type === "string" ? consumer.type : "";
    if (!type.trim()) {
      throw new Error(`plugin.toml: events.consumers[${i}].type is required`);
    }
    if (!EVENT_TYPE_RE.test(type)) {
      throw new Error(
        `plugin.toml: events.consumers[${i}].type \`${type}\` must be snake_case \`[a-z][a-z0-9_]*\``,
      );
    }
    const versions: unknown = consumer.schema_versions;
    if (versions !== undefined) {
      if (!Array.isArray(versions) || versions.length === 0) {
        throw new Error(`plugin.toml: events.consumers[${i}].schema_versions must not be empty`);
      }
      if (
        versions.some(
          (v) => !Number.isInteger(v) || (v as number) < 0 || (v as number) > 0xffffffff,
        )
      ) {
        throw new Error(
          `plugin.toml: events.consumers[${i}].schema_versions entries must be integers from 0 to 4294967295`,
        );
      }
    }
    const resourceClass =
      typeof consumer.resource_class === "string" ? consumer.resource_class.trim() : "";
    if (resourceClass && resourceClass !== "network") {
      throw new Error(
        `plugin.toml: events.consumers[${i}].resource_class \`${resourceClass}\` is not supported (only \`network\`)`,
      );
    }
    validateMessageRetention(`events.consumers[${i}]`, consumer.message_retention_period);
    validateEventScopeFields(`plugin.toml: events.consumers[${i}]`, type, consumer);
  }
  const produced = new Set<string>();
  for (const [i, producer] of (m.events?.producers ?? []).entries()) {
    const type = typeof producer.type === "string" ? producer.type : "";
    if (!EVENT_TYPE_RE.test(type)) {
      throw new Error(
        `plugin.toml: events.producers[${i}].type \`${type}\` must be snake_case \`[a-z][a-z0-9_]*\``,
      );
    }
    if (produced.has(type)) {
      throw new Error(`plugin.toml: events.producers[${i}].type \`${type}\` is duplicated`);
    }
    produced.add(type);
    if (HOST_EVENT_TYPES.has(producer.type)) {
      throw new Error(
        `plugin.toml: events.producers[${i}].type \`${producer.type}\` is emitted by the host ` +
          "(after a source's acquire handler returns); plugins may consume it but not publish it",
      );
    }
    validateScopeReason(`plugin.toml: events.producers[${i}]`, producer);
  }
}

/**
 * Validates `[[oidc.clients]]` fields as the host does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first client with a missing or bad field.
 */
function validateOidcClients(m: Manifest): void {
  for (const [i, client] of (m.oidc?.clients ?? []).entries()) {
    const text = (field: string): string =>
      typeof client[field] === "string" ? (client[field] as string) : "";
    if (!text("client_id").trim()) {
      throw new Error(`plugin.toml: oidc.clients[${i}].client_id is required`);
    }
    const callback = text("callback_path");
    if (!callback.trim() || !callback.startsWith("/")) {
      throw new Error(`plugin.toml: oidc.clients[${i}].callback_path must start with \`/\``);
    }
    if (!text("origin_config_key").trim()) {
      throw new Error(`plugin.toml: oidc.clients[${i}].origin_config_key is required`);
    }
  }
}

/** Most `[[webhooks]]` rows one plugin may declare. */
const MAX_WEBHOOKS = 8;

/** Highest request rate per minute a row may declare. */
const MAX_WEBHOOK_RATE_PER_MINUTE = 600;

/** Longest time a stored delivery may wait, in seconds (7 days). */
const MAX_WEBHOOK_RETENTION_SECS = 7 * 86_400;

/** Default time a stored delivery waits, in seconds (1 day). */
const DEFAULT_WEBHOOK_RETENTION_SECS = 86_400;

/** Default time a `respond` row gives its plugin, in milliseconds. */
const DEFAULT_WEBHOOK_RESPONSE_MS = 2_500;

/** Shortest time a `respond` row may give its plugin, in milliseconds. */
const MIN_WEBHOOK_RESPONSE_MS = 100;

/** Default distance of a signed timestamp from the host's clock, in seconds. */
const DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS = 300;

/** Largest such distance a rule may allow, in seconds (1 hour). */
const MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS = 3_600;

/** Longest header name a row may name, in bytes. */
const MAX_WEBHOOK_HEADER_NAME_BYTES = 64;

/** Longest signature prefix, in bytes. */
const MAX_WEBHOOK_SIGNATURE_PREFIX_LEN = 16;

/** Headers a row may never keep: they carry credentials or describe the hop. */
const FORBIDDEN_WEBHOOK_HEADERS = [
  "authorization",
  "connection",
  "cookie",
  "forwarded",
  "host",
  "keep-alive",
  "proxy-authorization",
  "set-cookie",
  "transfer-encoding",
  "upgrade",
  "x-forwarded-for",
  "x-real-ip",
];

/** Keys each signed scheme's table may carry; the host refuses any other. */
const SIGNATURE_FIELDS: Readonly<Record<"hmac-sha256" | "ed25519", readonly string[]>> = {
  "hmac-sha256": ["scheme", "header", "prefix", "encoding", "secret_setting"],
  ed25519: [
    "scheme",
    "header",
    "prefix",
    "encoding",
    "timestamp_header",
    "timestamp_tolerance_secs",
    "public_key_setting",
  ],
};

/**
 * Whether `name` is a lowercase HTTP header name (RFC 9110 token characters).
 *
 * @param name - Candidate header name.
 * @returns Whether the host accepts it.
 */
function isWebhookHeaderName(name: unknown): boolean {
  return (
    typeof name === "string" &&
    name.length > 0 &&
    name.length <= MAX_WEBHOOK_HEADER_NAME_BYTES &&
    /^[a-z0-9!#$%&'*+\-.^_`|~]+$/.test(name)
  );
}

/**
 * An integer field of a webhook row or its signature, or its default when
 * absent.
 *
 * @param row - Webhook row or signature table.
 * @param field - Field name.
 * @param fallback - Default.
 * @returns The value (`NaN` when not an integer).
 */
function webhookNumber<T extends object>(row: T, field: keyof T, fallback: number): number {
  const value: unknown = row[field];
  if (value === undefined) return fallback;
  return typeof value === "number" && Number.isInteger(value) ? value : Number.NaN;
}

/**
 * Validates one row's `respond` and `response_timeout_ms`.
 *
 * @param i - Row index.
 * @param row - Webhook row.
 * @throws {Error} Naming the row.
 */
function validateWebhookResponse(i: number, row: WebhookToml): void {
  const respond: unknown = row.respond ?? false;
  if (typeof respond !== "boolean") {
    throw new Error(`plugin.toml: webhooks[${i}].respond must be true or false`);
  }
  const timeout = webhookNumber(row, "response_timeout_ms", DEFAULT_WEBHOOK_RESPONSE_MS);
  if (!(timeout >= MIN_WEBHOOK_RESPONSE_MS && timeout <= MAX_WEBHOOK_RESPONSE_MS)) {
    throw new Error(
      `plugin.toml: webhooks[${i}].response_timeout_ms must be ${MIN_WEBHOOK_RESPONSE_MS}..=${MAX_WEBHOOK_RESPONSE_MS}`,
    );
  }
  if (!respond) {
    if (timeout !== DEFAULT_WEBHOOK_RESPONSE_MS) {
      throw new Error(`plugin.toml: webhooks[${i}].response_timeout_ms needs \`respond = true\``);
    }
    return;
  }
  if (row.signature?.scheme === "none") {
    throw new Error(
      `plugin.toml: webhooks[${i}].respond needs a signature scheme other than \`none\``,
    );
  }
  if (
    webhookNumber(row, "retention_secs", DEFAULT_WEBHOOK_RETENTION_SECS) !==
    DEFAULT_WEBHOOK_RETENTION_SECS
  ) {
    throw new Error(
      `plugin.toml: webhooks[${i}].retention_secs has no effect with \`respond = true\``,
    );
  }
}

/**
 * Validates an `ed25519` rule's timestamp fields.
 *
 * @param i - Row index.
 * @param signature - Signature table.
 * @throws {Error} Naming the row.
 */
function validateWebhookTimestamp(i: number, signature: WebhookToml["signature"]): void {
  const stamp: unknown = signature.timestamp_header;
  if (
    stamp !== undefined &&
    (typeof stamp !== "string" ||
      !isWebhookHeaderName(stamp) ||
      FORBIDDEN_WEBHOOK_HEADERS.includes(stamp) ||
      stamp === signature.header)
  ) {
    throw new Error(
      `plugin.toml: webhooks[${i}].signature.timestamp_header must be another lowercase header name the host may read`,
    );
  }
  const tolerance = webhookNumber(
    signature,
    "timestamp_tolerance_secs",
    DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS,
  );
  if (!(tolerance >= 1 && tolerance <= MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS)) {
    throw new Error(
      `plugin.toml: webhooks[${i}].signature.timestamp_tolerance_secs must be 1..=${MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS}`,
    );
  }
  if (stamp === undefined && tolerance !== DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS) {
    throw new Error(
      `plugin.toml: webhooks[${i}].signature.timestamp_tolerance_secs needs a \`timestamp_header\``,
    );
  }
}

/**
 * Validates `[[webhooks]]` the way the host's `validate_webhooks` does.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first bad row by its index.
 */
function validateWebhooks(m: Manifest): void {
  const rawRows: unknown = m.webhooks;
  if (rawRows != null && !Array.isArray(rawRows)) {
    throw new Error("plugin.toml: `webhooks` must be an array of tables");
  }
  const rows = m.webhooks ?? [];
  if (rows.length > MAX_WEBHOOKS) {
    throw new Error(`plugin.toml: at most ${MAX_WEBHOOKS} [[webhooks]] rows`);
  }
  const names = new Set<string>();
  for (const [i, row] of rows.entries()) {
    const name = typeof row.name === "string" ? row.name : "";
    if (!/^[a-z0-9][a-z0-9-]*$/.test(name) || name.length > MAX_WEBHOOK_NAME_BYTES) {
      throw new Error(
        `plugin.toml: webhooks[${i}].name must be \`[a-z0-9][a-z0-9-]*\` and at most ${MAX_WEBHOOK_NAME_BYTES} chars`,
      );
    }
    if (names.has(name)) {
      throw new Error(`plugin.toml: webhooks[${i}].name repeats an earlier row`);
    }
    names.add(name);
    const body = webhookNumber(row, "max_body_bytes", 64 * 1024);
    if (!(body >= 1 && body <= MAX_WEBHOOK_BODY_BYTES)) {
      throw new Error(
        `plugin.toml: webhooks[${i}].max_body_bytes must be 1..=${MAX_WEBHOOK_BODY_BYTES}`,
      );
    }
    const rate = webhookNumber(row, "rate_per_minute", 60);
    if (!(rate >= 1 && rate <= MAX_WEBHOOK_RATE_PER_MINUTE)) {
      throw new Error(
        `plugin.toml: webhooks[${i}].rate_per_minute must be 1..=${MAX_WEBHOOK_RATE_PER_MINUTE}`,
      );
    }
    const retention = webhookNumber(row, "retention_secs", DEFAULT_WEBHOOK_RETENTION_SECS);
    if (!(retention >= 60 && retention <= MAX_WEBHOOK_RETENTION_SECS)) {
      throw new Error(
        `plugin.toml: webhooks[${i}].retention_secs must be 60..=${MAX_WEBHOOK_RETENTION_SECS}`,
      );
    }
    const rawHeaders: unknown = row.headers;
    if (rawHeaders != null && !Array.isArray(rawHeaders)) {
      throw new Error(`plugin.toml: webhooks[${i}].headers must be an array of header names`);
    }
    const headers = row.headers ?? [];
    if (headers.length > MAX_WEBHOOK_HEADERS) {
      throw new Error(
        `plugin.toml: webhooks[${i}].headers lists more than ${MAX_WEBHOOK_HEADERS} names`,
      );
    }
    const kept = new Set<string>();
    for (const header of headers) {
      if (!isWebhookHeaderName(header)) {
        throw new Error(
          `plugin.toml: webhooks[${i}].headers entries must be lowercase header names`,
        );
      }
      if (FORBIDDEN_WEBHOOK_HEADERS.includes(header)) {
        throw new Error(`plugin.toml: webhooks[${i}].headers may not keep \`${header}\``);
      }
      if (kept.has(header)) {
        throw new Error(`plugin.toml: webhooks[${i}].headers repeats \`${header}\``);
      }
      kept.add(header);
    }
    validateWebhookResponse(i, row);
    const signature = row.signature ?? { scheme: "" };
    if (signature.scheme === "none") {
      const extra = Object.keys(signature).find((k) => k !== "scheme");
      if (extra !== undefined) {
        throw new Error(
          `plugin.toml: webhooks[${i}].signature.${extra} does not apply to \`scheme = "none"\``,
        );
      }
      continue;
    }
    const { scheme } = signature;
    if (scheme !== "hmac-sha256" && scheme !== "ed25519") {
      throw new Error(
        `plugin.toml: webhooks[${i}].signature.scheme must be \`none\`, \`hmac-sha256\` or \`ed25519\``,
      );
    }
    const unknown = Object.keys(signature).find((k) => !SIGNATURE_FIELDS[scheme].includes(k));
    if (unknown !== undefined) {
      throw new Error(
        `plugin.toml: webhooks[${i}].signature.${unknown} is not a field of \`scheme = "${scheme}"\``,
      );
    }
    const header = signature.header ?? "";
    if (!isWebhookHeaderName(header) || FORBIDDEN_WEBHOOK_HEADERS.includes(header)) {
      throw new Error(
        `plugin.toml: webhooks[${i}].signature.header must be a lowercase header name the host may read`,
      );
    }
    const rawPrefix: unknown = signature.prefix ?? "";
    if (typeof rawPrefix !== "string") {
      throw new Error(`plugin.toml: webhooks[${i}].signature.prefix must be a string`);
    }
    const prefix = rawPrefix;
    if (prefix.length > MAX_WEBHOOK_SIGNATURE_PREFIX_LEN || !/^[\x21-\x7e]*$/.test(prefix)) {
      throw new Error(
        `plugin.toml: webhooks[${i}].signature.prefix must be at most ${MAX_WEBHOOK_SIGNATURE_PREFIX_LEN} visible ASCII characters`,
      );
    }
    const encoding: unknown = signature.encoding;
    if (encoding !== undefined && encoding !== "hex" && encoding !== "base64") {
      throw new Error(
        `plugin.toml: webhooks[${i}].signature.encoding must be \`hex\` or \`base64\``,
      );
    }
    if (scheme === "ed25519") validateWebhookTimestamp(i, signature);
    const [field, type] =
      scheme === "ed25519"
        ? (["public_key_setting", "string"] as const)
        : (["secret_setting", "secret"] as const);
    const key = signature[field] ?? "";
    if (!(m.settings ?? []).some((s) => s.key === key && s.type === type)) {
      throw new Error(
        `plugin.toml: webhooks[${i}].signature.${field} must name a \`type = "${type}"\` entry in [[settings]]`,
      );
    }
  }
}

/**
 * Validates the network grants as the host does: `domains` entries, `tcp`
 * hosts and ports, and `address_cidrs`.
 *
 * @param m - Manifest under validation.
 * @throws {Error} Naming the first entry the host would refuse.
 */
function validateNetworkGrants(m: Manifest): void {
  const network = m.capabilities?.network;
  for (const domain of network?.domains ?? []) {
    if (!isDomainPattern(String(domain))) {
      throw new Error(
        `plugin.toml: capabilities.network.domains entry \`${domain}\` is not a valid hostname with an optional \`:port\` (IDNA ToASCII failed, percent-encoded host, a port on \`*\`, or a port that is not 1-65535 in plain digits)`,
      );
    }
  }
  for (const tcp of network?.tcp ?? []) {
    const host = String(tcp.host ?? "");
    const pattern = hostPattern(unbracketed(host));
    if (pattern === null || pattern === "*") {
      throw new Error(
        `plugin.toml: capabilities.network.tcp host \`${host}\` is not a valid hostname (\`*\` is a fetch grant only)`,
      );
    }
    const ports: unknown[] = tcp.ports ?? [];
    if (ports.length === 0) {
      throw new Error(
        `plugin.toml: capabilities.network.tcp host \`${host}\` must declare at least one port`,
      );
    }
    if (
      ports.some(
        (port) => !Number.isInteger(port) || (port as number) < 0 || (port as number) > 65535,
      )
    ) {
      throw new Error(
        `plugin.toml: capabilities.network.tcp host \`${host}\` ports must be integers from 0 to 65535`,
      );
    }
  }
  for (const cidr of network?.address_cidrs ?? []) {
    const err = cidrError(String(cidr));
    if (err) {
      throw new Error(`plugin.toml: capabilities.network.address_cidrs entry \`${cidr}\`: ${err}`);
    }
  }
}

/**
 * `host` without URL-form IPv6 brackets.
 *
 * @param host - Host as written.
 * @returns Trimmed host, brackets removed when both are present.
 */
function unbracketed(host: string): string {
  const trimmed = host.trim();
  return trimmed.startsWith("[") && trimmed.endsWith("]") ? trimmed.slice(1, -1) : trimmed;
}

/**
 * A port in canonical decimal (1-65535, no sign or leading zero).
 *
 * @param text - Port text.
 * @returns The port, or `null`.
 */
function canonicalPort(text: string): number | null {
  if (!/^[1-9][0-9]*$/.test(text)) return null;
  const port = Number(text);
  return port <= 65535 ? port : null;
}

/**
 * Splits a `domains` entry into its host pattern and optional port, as the
 * host's `split_domain_entry` does.
 *
 * @param entry - Trimmed entry.
 * @returns `[host, port]`, or `null` when a port or bracket is malformed.
 */
function splitDomainEntry(entry: string): [string, number | null] | null {
  if (entry.startsWith("[")) {
    const close = entry.indexOf("]");
    if (close < 0) return null;
    const host = entry.slice(1, close);
    const after = entry.slice(close + 1);
    if (after === "") return [host, null];
    if (!after.startsWith(":")) return null;
    const port = canonicalPort(after.slice(1));
    return port === null ? null : [host, port];
  }
  const colon = entry.lastIndexOf(":");
  if (colon >= 0 && !entry.slice(0, colon).includes(":")) {
    const port = canonicalPort(entry.slice(colon + 1));
    return port === null ? null : [entry.slice(0, colon), port];
  }
  return [entry, null];
}

/**
 * Whether `text` is an IPv6 address literal (no brackets or zone).
 *
 * @param text - Candidate.
 * @returns Whether it parses as IPv6.
 */
function isIpv6(text: string): boolean {
  if (!text.includes(":") || !/^[0-9A-Fa-f:.]+$/.test(text)) return false;
  try {
    new URL(`http://[${text}]/`);
    return true;
  } catch {
    return false;
  }
}

/**
 * Whether `text` is a dotted-quad IPv4 address in strict form.
 *
 * @param text - Candidate.
 * @returns Whether it parses as IPv4.
 */
function isIpv4(text: string): boolean {
  const parts = text.split(".");
  return (
    parts.length === 4 && parts.every((p) => /^(0|[1-9][0-9]{0,2})$/.test(p) && Number(p) <= 255)
  );
}

/**
 * The host pattern a `domains` or `tcp` host normalizes to, as the host's
 * `normalize_host_pattern` judges it: `*`, a `*.` wildcard, an IPv6 literal
 * or a valid IDNA hostname, trailing dots dropped.
 *
 * @param raw - Host half of the entry (no port).
 * @returns `"*"`, another non-null marker for a valid host, or `null`.
 */
function hostPattern(raw: string): string | null {
  const trimmed = raw.trim();
  // A scan, not `/\.+$/`, which backtracks on long runs of dots.
  let end = trimmed.length;
  while (end > 0 && trimmed[end - 1] === ".") end--;
  const host = trimmed.slice(0, end);
  if (!host || host.includes("%")) return null;
  if (host === "*") return "*";
  // The host trims the suffix after `*.` (`normalize_hostname`).
  if (host.startsWith("*.")) return hostnameAscii(host.slice(2).trim(), FORBIDDEN_NAME_CHARS);
  if (isIpv6(host)) return host;
  return hostnameAscii(host, FORBIDDEN_NAME_CHARS);
}

/**
 * Whether a `domains` entry is one the host's `normalize_domain_pattern`
 * accepts.
 *
 * @param raw - Entry as written.
 * @returns Whether the host accepts it.
 */
function isDomainPattern(raw: string): boolean {
  const entry = raw.trim();
  if (!entry || entry.includes("%")) return false;
  const split = splitDomainEntry(entry);
  if (split === null) return false;
  const pattern = hostPattern(split[0]);
  return pattern !== null && !(pattern === "*" && split[1] !== null);
}

/**
 * Parses an `address_cidrs` entry the way the host's `CidrGrant::parse` does.
 *
 * @param raw - Entry as written.
 * @returns The host's error text, or `null` when it parses.
 */
function cidrError(raw: string): string | null {
  const text = raw.trim();
  if (!text) return "empty CIDR";
  const slash = text.indexOf("/");
  if (slash < 0) {
    return isIpv4(text) || isIpv6(text) ? null : `invalid IP \`${text}\``;
  }
  const addr = text.slice(0, slash);
  const prefixText = text.slice(slash + 1);
  if (!/^\+?[0-9]+$/.test(prefixText) || Number(prefixText.replace("+", "")) > 255) {
    return `invalid CIDR prefix \`${prefixText}\``;
  }
  const v4 = isIpv4(addr);
  if (!v4 && !isIpv6(addr)) return `invalid CIDR address \`${addr}\``;
  const prefix = Number(prefixText.replace("+", ""));
  const max = v4 ? 32 : 128;
  return prefix > max ? `CIDR prefix ${prefix} exceeds ${max}` : null;
}

/** Newest compatibility date the pinned workerd binary honors. */
export const WORKERD_PIN_COMPAT_DATE = "2026-12-17";

/** Author flags allowed on this pin. Required together for Python guests. */
export const PYTHON_COMPATIBILITY_FLAGS = [
  "python_workers",
  "disable_python_external_sdk",
] as const;

/** Date written into the workerd config, plus a fallback warning when clamped. */
export interface AppliedCompatibilityDate {
  /** Author date on or before the pin, otherwise {@link WORKERD_PIN_COMPAT_DATE}. */
  applied: string;
  /** Wrangler-style warning when `applied` was clamped. `null` otherwise. */
  warning: string | null;
}

/**
 * Rejects a compatibility date that is not a real `YYYY-MM-DD`.
 *
 * A date newer than the pin is still valid. Load falls back and warns; see
 * {@link applyAuthorCompatibilityDate}.
 *
 * @param date - `workerd.compatibility_date`.
 * @throws {Error} When the date is not a calendar day.
 */
export function validateAuthorCompatibilityDate(date: string): void {
  if (!isCalendarDate(date)) {
    throw new Error("plugin.toml: workerd.compatibility_date must be a calendar YYYY-MM-DD");
  }
}

/**
 * Resolves an author compatibility date against this Bookclerk release.
 *
 * workerd enables flags whose default-on date is on or before the date it is
 * given, and refuses a date newer than the one baked into the binary. Wrangler
 * warns and starts at the newest date that binary supports. Bookclerk host
 * surfaces must use `applied`, the same date the isolate runs.
 *
 * @param date - `workerd.compatibility_date`.
 * @returns The date to pass to workerd, and a warning when it was clamped.
 * @throws {Error} When the date is not a calendar day.
 */
export function applyAuthorCompatibilityDate(date: string): AppliedCompatibilityDate {
  validateAuthorCompatibilityDate(date);
  if (date > WORKERD_PIN_COMPAT_DATE) {
    return {
      applied: WORKERD_PIN_COMPAT_DATE,
      warning: compatibilityDateFallbackWarning(date),
    };
  }
  return { applied: date, warning: null };
}

function compatibilityDateFallbackWarning(requested: string): string {
  return (
    `The latest compatibility date supported by the installed Bookclerk workerd runtime is "${WORKERD_PIN_COMPAT_DATE}",\n` +
    `but you've requested "${requested}". Falling back to "${WORKERD_PIN_COMPAT_DATE}"...\n` +
    "Features enabled by your requested compatibility date may not be available.\n" +
    "Upgrade Bookclerk to a release that supports this date."
  );
}

/**
 * Enforces the Python flag pair. Does not insert missing flags.
 *
 * @param flags - Author `compatibility_flags`.
 * @param python - True when the manifest declares a Python module. A
 * disk-only `.py` file is not enough.
 * @throws {Error} When a flag is outside the allowlist or the pair is wrong.
 */
export function validateAuthorCompatibilityFlags(flags: readonly string[], python: boolean): void {
  for (const flag of flags) {
    if (flag === "experimental") {
      throw new Error("plugin.toml: workerd.compatibility_flags `experimental` is host-only");
    }
    if (!(PYTHON_COMPATIBILITY_FLAGS as readonly string[]).includes(flag)) {
      throw new Error(`plugin.toml: workerd.compatibility_flags \`${flag}\` is not allowed`);
    }
  }
  const has = (name: string) => flags.includes(name);
  const both = PYTHON_COMPATIBILITY_FLAGS.every((flag) => has(flag));
  const any = PYTHON_COMPATIBILITY_FLAGS.some((flag) => has(flag));
  if (python && !both) {
    throw new Error(
      "plugin.toml: workerd.compatibility_flags must include python_workers and disable_python_external_sdk when the guest is Python",
    );
  }
  if (any && !python) {
    throw new Error("plugin.toml: workerd.compatibility_flags require a Python module");
  }
}

/**
 * True when the manifest declares Python (main `.py`, `type = "python"`, or a
 * `.py` load-set key). An explicit `path` is that key; `name` is used only
 * when `path` is omitted. Flags are not evidence.
 *
 * @param m - Manifest under validation.
 * @returns Whether Python flags and Pyodide consent hosts apply.
 */
export function declaresPython(m: Manifest): boolean {
  if ((m.runtime ?? "native") !== "workerd") return false;
  const main = m.workerd?.main_module ?? "";
  if (main.toLowerCase().endsWith(".py")) return true;
  for (const mod of m.modules ?? []) {
    const type = (mod.type ?? "js").toLowerCase();
    const path = (mod.path || mod.name || "").toLowerCase();
    if (type === "python" || path.endsWith(".py")) return true;
  }
  return false;
}

/**
 * Spawn/load refusal for a declared-but-unbuilt surface.
 *
 * Every manifest surface is implemented today (`[[kv_namespaces]]` and
 * `[queues]` included); the hook stays so a future table can refuse load
 * with "not implemented yet" without touching the callers.
 *
 * @param _m - Manifest to inspect.
 * @returns The refusal, or `null` when load may continue.
 */
export function unimplementedSurface(_m: Manifest): string | null {
  return null;
}

/**
 * Checks main and `[[modules]]` extensions. Unimplemented extensions say
 * "not implemented yet". A type that disagrees with the extension is rejected.
 *
 * @param mainModule - `[workerd].main_module`.
 * @param modules - `[[modules]]` rows.
 * @throws {Error} When a file would not be embedded or its type disagrees.
 */
export function validateModuleDeclarations(
  mainModule: string,
  modules: ReadonlyArray<{ name: string; path?: string; type?: string }>,
): void {
  if (embedClass(mainModule) == null) {
    throw new Error(`plugin.toml: workerd.main_module \`${mainModule}\` is not implemented yet`);
  }
  for (const mod of modules) {
    const path = mod.path || mod.name;
    const embed = embedClass(path);
    if (embed == null) {
      throw new Error(`plugin.toml: [[modules]] \`${path}\` is not implemented yet`);
    }
    const type = mod.type ?? "js";
    if (!moduleTypeMatches(embed, type)) {
      throw new Error(
        `plugin.toml: [[modules]] \`${path}\` type \`${type}\` does not match the file extension`,
      );
    }
  }
}

/**
 * Relative key a modules-directory walk uses for a `[[modules]]` path.
 *
 * `.` segments are dropped, then a leading modules-dir prefix is removed, so
 * `./modules/index.js` and `modules/pkg/./echo.wasm` match walk keys.
 * `..` segments are left in place.
 *
 * @param modulesDir - `[workerd].modules_dir`.
 * @param raw - Author path or name.
 * @returns Slash-separated key with a leading modules-dir prefix removed.
 */
export function moduleLoadKey(modulesDir: string, raw: string): string {
  const key = normalizeDotSegments(raw);
  const dir = normalizeDotSegments(trimSlashes(modulesDir));
  if (dir && key.startsWith(`${dir}/`)) return key.slice(dir.length + 1);
  return key;
}

function trimSlashes(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && value[start] === "/") start += 1;
  while (end > start && value[end - 1] === "/") end -= 1;
  return value.slice(start, end);
}

function normalizeDotSegments(raw: string): string {
  const slash = raw.replace(/\\/g, "/");
  const parts: string[] = [];
  let start = 0;
  for (let i = 0; i <= slash.length; i += 1) {
    if (i !== slash.length && slash[i] !== "/") continue;
    const segment = slash.slice(start, i);
    if (segment !== ".") parts.push(segment);
    start = i + 1;
  }
  return parts.join("/");
}

/**
 * True when the walk embeds this filename.
 *
 * @param path - Module path or filename.
 * @returns Whether the extension is `.js`, `.mjs`, `.py`, `.wasm`, or `.json`.
 */
export function workerdModuleIsEmbedded(path: string): boolean {
  return embedClass(path) != null;
}

function embedClass(path: string): "js" | "python" | "wasm" | "json" | null {
  const lower = path.toLowerCase();
  if (lower.endsWith(".py")) return "python";
  if (lower.endsWith(".wasm")) return "wasm";
  if (lower.endsWith(".mjs") || lower.endsWith(".js")) return "js";
  if (lower.endsWith(".json")) return "json";
  return null;
}

function moduleTypeMatches(embed: string, moduleType: string): boolean {
  const kind = moduleType.trim().toLowerCase();
  if (embed === "python") return kind === "python";
  if (embed === "wasm") return kind === "wasm";
  if (embed === "json") return kind === "json";
  if (embed === "js")
    return kind === "js" || kind === "javascript" || kind === "esm" || kind === "esmodule";
  return false;
}

function isCalendarDate(text: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(text)) return false;
  const year = Number(text.slice(0, 4));
  const month = Number(text.slice(5, 7));
  const day = Number(text.slice(8, 10));
  const max = daysInMonth(year, month);
  return max != null && day >= 1 && day <= max;
}

function daysInMonth(year: number, month: number): number | null {
  if (month === 2) return isLeapYear(year) ? 29 : 28;
  if ([1, 3, 5, 7, 8, 10, 12].includes(month)) return 31;
  if ([4, 6, 9, 11].includes(month)) return 30;
  return null;
}

function isLeapYear(year: number): boolean {
  return (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
}

/** Most `[triggers] crons` entries one manifest may declare (host `MAX_CRON_TRIGGERS`). */
export const MAX_CRON_TRIGGERS = 8;

/** Longest cron source in bytes (ABI `maxCronBytes`). */
export { MAX_CRON_BYTES };

/** One cron field: its name in errors, bounds, and accepted names from `min`. */
interface CronField {
  /** Field name used in error messages. */
  name: string;
  /** Smallest accepted value. */
  min: number;
  /** Largest accepted value (day of week accepts `7` for Sunday). */
  max: number;
  /** Three-letter names for `min..`, in order; empty when names are refused. */
  names: readonly string[];
}

/** The five cron fields in source order, as the host's `FIELDS` declares them. */
const CRON_FIELDS: readonly CronField[] = [
  { name: "minute", min: 0, max: 59, names: [] },
  { name: "hour", min: 0, max: 23, names: [] },
  { name: "day of month", min: 1, max: 31, names: [] },
  {
    name: "month",
    min: 1,
    max: 12,
    names: ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"],
  },
  { name: "day of week", min: 0, max: 7, names: ["sun", "mon", "tue", "wed", "thu", "fri", "sat"] },
];

/**
 * Parses one cron value (number or name) the way the host's `parse_value` does.
 *
 * @param text - Value text.
 * @param spec - Field the value belongs to.
 * @returns The value, or an error message.
 */
function cronValue(text: string, spec: CronField): number | string {
  if (!text) return `${spec.name} has an empty value`;
  let value: number;
  if (/^[0-9]+$/.test(text)) {
    if (text.length > 2) return `${spec.name} value \`${text}\` is out of range`;
    value = Number(text);
  } else {
    const index = spec.names.indexOf(text.toLowerCase());
    if (index < 0) return `${spec.name} value \`${text}\` is not recognized`;
    value = spec.min + index;
  }
  if (value < spec.min || value > spec.max) {
    return `${spec.name} value ${value} is outside ${spec.min}-${spec.max}`;
  }
  return value;
}

/**
 * Checks one comma-separated cron field the way the host's `parse_field`
 * does: values, ranges and steps inside the field's bounds.
 *
 * @param text - Field text.
 * @param spec - Field bounds.
 * @returns The first failed rule, or `null`.
 */
function cronFieldError(text: string, spec: CronField): string | null {
  for (const item of text.split(",")) {
    const slash = item.indexOf("/");
    const range = slash < 0 ? item : item.slice(0, slash);
    if (slash >= 0) {
      const step = item.slice(slash + 1);
      if (!/^[0-9]{1,2}$/.test(step)) return `${spec.name} step \`${step}\` is invalid`;
      const n = Number(step);
      if (n === 0 || n > spec.max) return `${spec.name} step ${n} is outside 1-${spec.max}`;
    }
    if (range === "*") continue;
    const dash = range.indexOf("-");
    if (dash >= 0) {
      const a = cronValue(range.slice(0, dash), spec);
      if (typeof a === "string") return a;
      const b = cronValue(range.slice(dash + 1), spec);
      if (typeof b === "string") return b;
      if (a > b) return `${spec.name} range ${a}-${b} is reversed`;
    } else {
      const a = cronValue(range, spec);
      if (typeof a === "string") return a;
    }
  }
  return null;
}

/**
 * Decodes `[triggers] crons` the way the host does while reading the
 * manifest, before any rule runs: an array of ASCII five-field schedules
 * whose values, ranges and steps are in bounds. Whether a schedule ever
 * fires is checked by the host when the package is installed.
 *
 * @param crons - The `crons` array as parsed from TOML.
 * @returns The schedules normalized to single spaces.
 * @throws Error naming the first entry that is malformed.
 */
function decodeCrons(crons: unknown): string[] {
  if (!Array.isArray(crons)) {
    throw new Error("plugin.toml: triggers.crons must be an array of strings");
  }
  const out: string[] = [];
  for (const [i, raw] of crons.entries()) {
    if (
      typeof raw !== "string" ||
      raw.length > MAX_CRON_BYTES ||
      !/^[\x20-\x7e\t\n\f\r]*$/.test(raw)
    ) {
      throw new Error(
        `plugin.toml: triggers.crons[${i}] must be an ASCII string of at most ${MAX_CRON_BYTES} bytes`,
      );
    }
    const fields = raw
      .trim()
      .split(/\s+/)
      .filter((f) => f.length > 0);
    if (fields.length !== 5) {
      throw new Error(
        `plugin.toml: triggers.crons[${i}] \`${raw}\` needs 5 fields (minute hour day-of-month month day-of-week)`,
      );
    }
    for (const [j, field] of fields.entries()) {
      const err = cronFieldError(field, CRON_FIELDS[j]!);
      if (err) throw new Error(`plugin.toml: triggers.crons[${i}] ${err}`);
    }
    out.push(fields.join(" "));
  }
  return out;
}

/**
 * Checks the decoded cron list the way the host's `validate` does: at most
 * {@link MAX_CRON_TRIGGERS} entries and no duplicates.
 *
 * @param schedules - Normalized schedules from {@link decodeCrons}.
 * @throws Error naming the first rule that fails.
 */
function cronListError(schedules: readonly string[]): void {
  if (schedules.length > MAX_CRON_TRIGGERS) {
    throw new Error(
      `plugin.toml: triggers.crons has ${schedules.length} entries; at most ${MAX_CRON_TRIGGERS} are allowed`,
    );
  }
  const seen = new Set<string>();
  for (const [i, normalized] of schedules.entries()) {
    if (seen.has(normalized)) {
      throw new Error(`plugin.toml: triggers.crons[${i}] \`${normalized}\` is duplicated`);
    }
    seen.add(normalized);
  }
}

/**
 * Checks `[triggers] crons` on its own: the host's decode rules (ASCII, five
 * fields, values, ranges and steps in bounds), then at most
 * {@link MAX_CRON_TRIGGERS} entries with no duplicates once whitespace is
 * normalized. Never-firing schedules are checked by the host when the
 * package is installed (`CronSchedule::parse`).
 *
 * @param crons - The `crons` array as parsed from TOML.
 * @throws Error naming the first entry that is malformed.
 */
export function validateCrons(crons: unknown): void {
  cronListError(decodeCrons(crons));
}
