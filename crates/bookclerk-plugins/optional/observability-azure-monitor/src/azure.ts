/**
 * Plans the Azure Monitor request for one batch, and the sign-in, from the
 * instance's settings.
 *
 * Pure and sans-IO: {@link resolveTarget} turns the settings into the URL
 * per signal and {@link signInOf} into the way a token is had (or a typed
 * failure), so tests drive the same code the entrypoint runs.
 *
 * Azure Monitor takes OTLP through a data collection rule (DCR): logs and
 * traces at the logs ingestion endpoint,
 * `/datacollectionRules/<dcr>/streams/Microsoft-OTLP-Logs/otlp/v1/logs` and
 * `…/Microsoft-OTLP-Traces/otlp/v1/traces`, and metrics at the metrics
 * ingestion endpoint, `…/streams/<Custom-Metrics-…>/otlp/v1/metrics`. Both
 * endpoints are hosts under `ingest.monitor.azure.com`.
 *
 * @module
 */

/** The three signals. */
export type Signal = "logs" | "traces" | "metrics";

/** A setting the operator must fix; the batch cannot be sent. */
export class SettingsError extends Error {
  override readonly name = "SettingsError";
}

/** The signal's endpoint is not set: this instance does not send it. */
export class MissingEndpointError extends SettingsError {}

/** The instance's settings and secret, as `env.CONFIG` and `env.SECRETS` carry them. */
export interface Settings {
  /** `logs_endpoint`: the rule's logs ingestion host, under `ingest.monitor.azure.com`; logs and spans are not sent without it. */
  logsEndpoint?: unknown;
  /** `metrics_endpoint`: the rule's metrics ingestion host, under `metrics.ingest.monitor.azure.com`; metrics are not sent without it. */
  metricsEndpoint?: unknown;
  /** `dcr_id`: the data collection rule's immutable ID, `dcr-` and 32 hex digits; required. */
  dcrId?: unknown;
  /** `metrics_stream`: the rule's `Custom-Metrics-` stream for metrics; `Custom-Metrics-Otel` when empty. */
  metricsStream?: unknown;
  /** `application_id`: an Application Insights resource's application ID, a GUID; empty for a rule not made by Application Insights. */
  applicationId?: unknown;
  /** `tenant_id`: the app registration's Entra tenant, a GUID or verified domain; empty for a managed identity. */
  tenantId?: unknown;
  /** `client_id`: the app registration's client ID, or a user-assigned managed identity's; a GUID. */
  clientId?: unknown;
  /** The `client_secret` secret: the app registration's secret; empty for a managed identity. */
  clientSecret?: string | undefined;
}

/** Where one signal is sent. */
export interface Target {
  /** The full URL to `POST` to. */
  url: string;
  /** Request headers other than `content-type`, `content-encoding` and auth. */
  headers: [string, string][];
  /** Resource attributes to add where a resource lacks them. */
  attributes: [string, string][];
}

/** The resource attribute Application Insights files OTLP data by. */
export const APPLICATION_ID_ATTRIBUTE = "microsoft.applicationId";

/** How the plugin gets a token for `https://monitor.azure.com`. */
export type SignIn =
  | {
      /** An app registration's client secret, exchanged with Entra ID. */
      kind: "clientSecret";
      /** The tenant. */
      tenantId: string;
      /** The application (client) ID. */
      clientId: string;
      /** The client secret. */
      clientSecret: string;
    }
  | {
      /** The managed identity of the Azure machine, from its metadata service. */
      kind: "managedIdentity";
      /** A user-assigned identity's client ID; the system identity when absent. */
      clientId: string | undefined;
    };

/** The audience every token is for. */
export const RESOURCE = "https://monitor.azure.com";

/** The stream logs are sent to. */
export const LOGS_STREAM = "Microsoft-OTLP-Logs";

/** The stream spans are sent to. */
export const TRACES_STREAM = "Microsoft-OTLP-Traces";

/** The default stream for metrics. */
export const DEFAULT_METRICS_STREAM = "Custom-Metrics-Otel";

/** A DCR's immutable ID. */
const DCR_ID = /^dcr-[0-9a-f]{32}$/;

/** A custom metrics stream name. */
const METRICS_STREAM = /^Custom-Metrics-[A-Za-z][A-Za-z0-9_-]{0,99}$/;

/** A GUID, as Entra IDs are written. */
const GUID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;

/** A tenant's verified domain, such as `contoso.onmicrosoft.com`. */
const TENANT_DOMAIN = /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;

/** One DNS label. */
const LABEL = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;

/**
 * Reads an optional string setting, trimmed; empty means absent.
 *
 * @param value - The setting's value.
 * @param key - The setting key, for errors.
 * @returns The trimmed string, or `undefined`.
 * @throws {SettingsError} When the value is not a string.
 */
function text(value: unknown, key: string): string | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string") throw new SettingsError(`${key} must be text`);
  const trimmed = value.trim();
  return trimmed === "" ? undefined : trimmed;
}

/**
 * Reads an ingestion endpoint: a host under `ingest.monitor.azure.com`,
 * with or without `https://` and a trailing slash.
 *
 * @param value - The setting's value.
 * @param key - The setting key, for errors.
 * @param suffix - The domain the host must be under.
 * @returns The endpoint's origin, or `undefined` when unset.
 * @throws {SettingsError} When it is not such an endpoint.
 */
function endpoint(value: unknown, key: string, suffix: string): string | undefined {
  const raw = text(value, key);
  if (raw === undefined) return undefined;
  const host = raw
    .replace(/^https:\/\//i, "")
    .replace(/\/+$/, "")
    .toLowerCase();
  const labels = host.split(".");
  if (
    !host.endsWith(`.${suffix}`) ||
    labels.length > 10 ||
    !labels.every((label) => LABEL.test(label))
  ) {
    throw new SettingsError(`${key} must be an https endpoint under ${suffix}`);
  }
  return `https://${host}`;
}

/**
 * The data collection rule's immutable ID.
 *
 * @param settings - The settings.
 * @returns The ID, lower case.
 * @throws {SettingsError} When it is missing or malformed.
 */
function dcrOf(settings: Settings): string {
  const id = text(settings.dcrId, "dcr_id")?.toLowerCase();
  if (id === undefined) throw new SettingsError("set dcr_id, the rule's immutable ID");
  if (!DCR_ID.test(id)) {
    throw new SettingsError("dcr_id must be the rule's immutable ID: dcr- and 32 hex digits");
  }
  return id;
}

/**
 * Where one signal is sent.
 *
 * @param settings - The settings.
 * @param signal - The batch's signal.
 * @param userAgent - The `user-agent` header.
 * @returns The target.
 * @throws {MissingEndpointError} When the signal's endpoint is not set.
 * @throws {SettingsError} When the rule is missing, or the endpoint, the
 *   metrics stream or the application ID is malformed.
 */
export function resolveTarget(settings: Settings, signal: Signal, userAgent: string): Target {
  const dcr = dcrOf(settings);
  let origin: string | undefined;
  let stream: string;
  if (signal === "metrics") {
    origin = endpoint(
      settings.metricsEndpoint,
      "metrics_endpoint",
      "metrics.ingest.monitor.azure.com",
    );
    if (origin === undefined)
      throw new MissingEndpointError("set metrics_endpoint to send metrics");
    stream = text(settings.metricsStream, "metrics_stream") ?? DEFAULT_METRICS_STREAM;
    if (!METRICS_STREAM.test(stream)) {
      throw new SettingsError("metrics_stream must be a Custom-Metrics- stream of the rule");
    }
  } else {
    origin = endpoint(settings.logsEndpoint, "logs_endpoint", "ingest.monitor.azure.com");
    if (origin === undefined) throw new MissingEndpointError(`set logs_endpoint to send ${signal}`);
    if (origin.endsWith(".metrics.ingest.monitor.azure.com")) {
      throw new SettingsError("logs_endpoint is a metrics endpoint; use the logs ingestion one");
    }
    stream = signal === "logs" ? LOGS_STREAM : TRACES_STREAM;
  }
  const attributes: [string, string][] = [];
  const application = text(settings.applicationId, "application_id");
  if (application !== undefined) {
    if (!GUID.test(application)) throw new SettingsError("application_id must be a GUID");
    attributes.push([APPLICATION_ID_ATTRIBUTE, application]);
  }
  return {
    url: `${origin}/datacollectionRules/${dcr}/streams/${stream}/otlp/v1/${signal}`,
    headers: [["user-agent", userAgent]],
    attributes,
  };
}

/**
 * The signals the settings can send.
 *
 * @param settings - The settings.
 * @returns The signals, in order.
 * @throws {SettingsError} When the rule or an endpoint that is set is
 *   malformed, or no endpoint is set.
 */
export function sendableSignals(settings: Settings): Signal[] {
  const signals: Signal[] = [];
  for (const signal of ["logs", "traces", "metrics"] as const) {
    try {
      resolveTarget(settings, signal, "");
      signals.push(signal);
    } catch (err) {
      if (!(err instanceof MissingEndpointError)) throw err;
    }
  }
  if (signals.length === 0) throw new SettingsError("set logs_endpoint, metrics_endpoint or both");
  return signals;
}

/**
 * How a token is had.
 *
 * @param settings - The settings.
 * @returns An app registration when the tenant, client ID and secret are
 *   all set; the managed identity when the tenant and secret are not.
 * @throws {SettingsError} When only some of the three are set, or one is
 *   malformed.
 */
export function signInOf(settings: Settings): SignIn {
  const tenantId = text(settings.tenantId, "tenant_id");
  const clientId = text(settings.clientId, "client_id");
  const clientSecret = text(settings.clientSecret, "client_secret");
  if (clientId !== undefined && !GUID.test(clientId)) {
    throw new SettingsError("client_id must be a GUID");
  }
  if (tenantId === undefined && clientSecret === undefined) {
    return { kind: "managedIdentity", clientId: clientId?.toLowerCase() };
  }
  if (tenantId === undefined || clientId === undefined || clientSecret === undefined) {
    throw new SettingsError(
      "set tenant_id, client_id and client_secret together, or none of them for a managed identity",
    );
  }
  if (!GUID.test(tenantId) && !TENANT_DOMAIN.test(tenantId.toLowerCase())) {
    throw new SettingsError("tenant_id must be a GUID or the tenant's domain");
  }
  return { kind: "clientSecret", tenantId: tenantId.toLowerCase(), clientId, clientSecret };
}
