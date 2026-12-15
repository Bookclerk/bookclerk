/**
 * Plans the Telemetry API request for one batch from the instance's
 * settings.
 *
 * Pure and sans-IO: {@link resolveTarget} turns the settings and the key's
 * project into the URL, the headers and the resource attributes per signal
 * (or a typed failure), so tests drive the same code the entrypoint runs.
 *
 * The endpoint is `https://telemetry.googleapis.com/v1/<signal>`, or
 * `https://telemetry.<region>.rep.googleapis.com/v1/<signal>` for a
 * region. Every request names its quota project in `X-Goog-User-Project`;
 * the data's project is the `gcp.project_id` resource attribute, and a
 * metric point also needs a location (`cloud.region`, `global` without a
 * region) and an instance (`service.instance.id`, which the host sends for
 * a node).
 *
 * @module
 */

import { PROJECT_ID } from "./account.ts";

/** The three signals. */
export type Signal = "logs" | "traces" | "metrics";

/** A setting the operator must fix; the batch cannot be sent. */
export class SettingsError extends Error {
  override readonly name = "SettingsError";
}

/** The instance's settings, as `env.CONFIG` carries them. */
export interface Settings {
  /** `project_id`: the project data is written to; the key's project when empty. */
  projectId?: unknown;
  /** `quota_project`: the project billed for the calls; `project_id` when empty. */
  quotaProject?: unknown;
  /** `region`: a Google Cloud region for the regional endpoint and metric location; the global endpoint when empty. */
  region?: unknown;
}

/** Where and how one signal is sent. */
export interface Target {
  /** The full URL to `POST` to. */
  url: string;
  /** Request headers other than `content-type`, `content-encoding` and auth. */
  headers: [string, string][];
  /** Resource attributes to add where a resource lacks them. */
  attributes: [string, string][];
}

/** A Google Cloud region, such as `us-central1` or `europe-west1`. */
const REGION = /^[a-z]+-[a-z]+[0-9]{1,2}$/;

/** `service.instance.id` for a resource that has none (metrics need one). */
export const FALLBACK_INSTANCE = "bookclerkd";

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
 * The project data is written to.
 *
 * @param settings - The settings.
 * @param keyProject - The service account key's project, when a key is set.
 * @returns The project ID.
 * @throws {SettingsError} When none is set or it is malformed.
 */
export function projectOf(settings: Settings, keyProject: string | undefined): string {
  const project = text(settings.projectId, "project_id") ?? keyProject;
  if (project === undefined) {
    throw new SettingsError("set project_id: without a service account key it has no default");
  }
  if (!PROJECT_ID.test(project)) throw new SettingsError("project_id is not a project ID");
  return project;
}

/**
 * Plans where and how one signal is sent.
 *
 * @param settings - The instance's settings.
 * @param keyProject - The service account key's project, when a key is set.
 * @param signal - The batch's signal.
 * @param userAgent - The `User-Agent` to send.
 * @returns The target.
 * @throws {SettingsError} When a setting is missing or malformed.
 */
export function resolveTarget(
  settings: Settings,
  keyProject: string | undefined,
  signal: Signal,
  userAgent: string,
): Target {
  const project = projectOf(settings, keyProject);
  const quota = text(settings.quotaProject, "quota_project") ?? project;
  if (!PROJECT_ID.test(quota)) throw new SettingsError("quota_project is not a project ID");
  const region = text(settings.region, "region");
  if (region !== undefined && !REGION.test(region)) {
    throw new SettingsError("region is not a Google Cloud region, such as europe-west1");
  }
  const host =
    region === undefined ? "telemetry.googleapis.com" : `telemetry.${region}.rep.googleapis.com`;
  const attributes: [string, string][] = [["gcp.project_id", project]];
  if (signal === "metrics") {
    attributes.push(["cloud.region", region ?? "global"]);
    attributes.push(["service.instance.id", FALLBACK_INSTANCE]);
  }
  return {
    url: `https://${host}/v1/${signal}`,
    headers: [
      ["user-agent", userAgent],
      ["x-goog-user-project", quota],
    ],
    attributes,
  };
}
