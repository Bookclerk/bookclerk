/**
 * Plans the CloudWatch OTLP request for one batch from the instance's
 * settings.
 *
 * Pure and sans-IO: {@link resolveTarget} turns the settings into the URL,
 * the service to sign for and the headers per signal (or a typed failure),
 * so tests drive the same code the entrypoint runs. Nothing here sees a
 * batch body or a credential other than an API key's shape.
 *
 * The endpoints (CloudWatch's OTLP documentation):
 *
 * | Signal  | URL                                         | SigV4 service |
 * | ------- | ------------------------------------------- | ------------- |
 * | logs    | `https://logs.<region>.amazonaws.com/v1/logs`       | `logs`        |
 * | traces  | `https://xray.<region>.amazonaws.com/v1/traces`     | `xray`        |
 * | metrics | `https://monitoring.<region>.amazonaws.com/v1/metrics` | `monitoring`  |
 *
 * Logs name their log group and stream in `x-aws-log-group` and
 * `x-aws-log-stream`; spans may (both or neither) to land in a log group of
 * the operator's own instead of `aws/spans`.
 *
 * @module
 */

/** The three signals. */
export type Signal = "logs" | "traces" | "metrics";

/** A setting the operator must fix; the batch cannot be sent. */
export class SettingsError extends Error {
  override readonly name = "SettingsError";
}

/** `log_group` is not set: this instance does not send logs. */
export class MissingLogGroupError extends SettingsError {}

/** The instance's settings, as `env.CONFIG` and `env.SECRETS` carry them. */
export interface Settings {
  /** `region`: the AWS region to send to, such as `us-east-1`; required. */
  region?: unknown;
  /** `log_group`: the existing CloudWatch Logs group logs go to; logs are not sent without it. */
  logGroup?: unknown;
  /** `log_stream`: the stream in `log_group`; `bookclerk` when empty. */
  logStream?: unknown;
  /** `traces_log_group`: an existing group of the operator's for spans; X-Ray's `aws/spans` when empty. */
  tracesLogGroup?: unknown;
  /** `traces_log_stream`: the stream for spans in `traces_log_group`; `bookclerk` when empty. */
  tracesLogStream?: unknown;
  /** The `<signal>_api_key` secrets. */
  apiKeys?: Partial<Record<Signal, unknown>>;
}

/** Where and how one signal is sent. */
export interface Target {
  /** The full URL to `POST` to. */
  url: string;
  /** The region in the SigV4 scope. */
  region: string;
  /** The service in the SigV4 scope. */
  service: string;
  /** Request headers other than `content-type`, `content-encoding` and auth. */
  headers: [string, string][];
  /** The signal's API key, sent as a Bearer token instead of signing. */
  apiKey?: string;
}

/** Each signal's host label and SigV4 service. */
const SERVICES: Record<Signal, { host: string; service: string; path: string }> = {
  logs: { host: "logs", service: "logs", path: "/v1/logs" },
  traces: { host: "xray", service: "xray", path: "/v1/traces" },
  metrics: { host: "monitoring", service: "monitoring", path: "/v1/metrics" },
};

/** An AWS region name, such as `us-east-1`, `us-gov-west-1` or `cn-north-1`. */
const REGION = /^[a-z]{2,4}(-[a-z]+)+-[0-9]{1,2}$/;

/** A log group name: CloudWatch Logs' characters, 1 to 512 of them. */
const LOG_GROUP = /^[A-Za-z0-9._\-/#]{1,512}$/;

/** A log stream name: visible ASCII and spaces, no `:` or `*`. */
const LOG_STREAM = /^[\x20-\x29\x2b-\x39\x3b-\x7e]{1,512}$/;

/** An API key: visible ASCII. */
const API_KEY = /^[\x21-\x7e]{1,4096}$/;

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
 * Checks the region.
 *
 * @param settings - The settings.
 * @returns The region.
 * @throws {SettingsError} When it is missing or not a region name.
 */
export function regionOf(settings: Settings): string {
  const region = text(settings.region, "region");
  if (region === undefined) throw new SettingsError("set the region, such as us-east-1");
  if (!REGION.test(region)) throw new SettingsError("region is not an AWS region name");
  return region;
}

/**
 * Checks a log group and stream pair.
 *
 * @param group - The group, if set.
 * @param stream - The stream, if set.
 * @param prefix - The settings' prefix, for errors (`` or `traces_`).
 * @returns The headers that name them.
 * @throws {SettingsError} When either is malformed.
 */
function logHeaders(
  group: string | undefined,
  stream: string | undefined,
  prefix: string,
): [string, string][] {
  if (group === undefined) return [];
  if (!LOG_GROUP.test(group)) {
    throw new SettingsError(`${prefix}log_group may hold only letters, digits and ._-/#`);
  }
  if (group === "aws/spans") {
    throw new SettingsError(`${prefix}log_group must not be aws/spans; leave it empty for that`);
  }
  const name = stream ?? "bookclerk";
  if (!LOG_STREAM.test(name)) {
    throw new SettingsError(`${prefix}log_stream must be visible characters without : or *`);
  }
  return [
    ["x-aws-log-group", group],
    ["x-aws-log-stream", name],
  ];
}

/**
 * Plans where and how one signal is sent.
 *
 * @param settings - The instance's settings.
 * @param signal - The batch's signal.
 * @param userAgent - The `User-Agent` to send.
 * @returns The target.
 * @throws {SettingsError} When the settings cannot reach CloudWatch for
 *   this signal.
 */
export function resolveTarget(settings: Settings, signal: Signal, userAgent: string): Target {
  const region = regionOf(settings);
  const { host, service, path } = SERVICES[signal];
  const domain = region.startsWith("cn-") ? "amazonaws.com.cn" : "amazonaws.com";
  const headers: [string, string][] = [["user-agent", userAgent]];
  if (signal === "logs") {
    const group = text(settings.logGroup, "log_group");
    if (group === undefined) {
      throw new MissingLogGroupError("set log_group, a log group that exists, to send logs");
    }
    headers.push(...logHeaders(group, text(settings.logStream, "log_stream"), ""));
  } else if (signal === "traces") {
    headers.push(
      ...logHeaders(
        text(settings.tracesLogGroup, "traces_log_group"),
        text(settings.tracesLogStream, "traces_log_stream"),
        "traces_",
      ),
    );
  }
  const target: Target = {
    url: `https://${host}.${region}.${domain}${path}`,
    region,
    service,
    headers,
  };
  const apiKey = text(settings.apiKeys?.[signal], `${signal}_api_key`);
  if (apiKey !== undefined) {
    if (!API_KEY.test(apiKey)) throw new SettingsError(`${signal}_api_key is not an API key`);
    target.apiKey = apiKey;
  }
  return target;
}
