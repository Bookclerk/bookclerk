/**
 * Loki settings and answers, without I/O.
 *
 * @module
 */

import type { NetworkGrant } from "@bookclerk/plugin-sdk/workerd";
import {
  SettingsError,
  approvedDestination,
  basicAuth,
  endpointUrl,
  listSetting,
} from "@bookclerk/cloud-telemetry/destination";

/** Loki's push path, used when the URL names none. */
export const PUSH_PATH = "/loki/api/v1/push";

/** Most extra labels. */
export const MAX_LABELS = 8;

/** What the instance's settings say, as read from `env`. */
export interface Settings {
  /** `url`. */
  url: string | undefined;
  /** `username`. */
  username: string | undefined;
  /** `password` (a secret). */
  password: string | undefined;
  /** `tenant_id`. */
  tenantId: string | undefined;
  /** `labels`. */
  labels: string | undefined;
  /** `structured_metadata`. */
  structuredMetadata: boolean | undefined;
}

/** Where and how to push. */
export interface Target {
  /** The push URL. */
  url: string;
  /** Request headers. */
  headers: [string, string][];
  /** Attributes sent as labels. */
  labels: string[];
  /** Whether to send structured metadata. */
  structuredMetadata: boolean;
}

/**
 * Plans the push from the settings.
 *
 * @param settings - The settings.
 * @param network - `env.NETWORK`.
 * @param userAgent - The `User-Agent` to send.
 * @returns The target.
 * @throws {SettingsError} When a setting cannot work.
 */
export function resolveTarget(
  settings: Settings,
  network: NetworkGrant | undefined,
  userAgent: string,
): Target {
  approvedDestination(network, "url");
  const url = endpointUrl(settings.url ?? "", "url", PUSH_PATH);
  const headers: [string, string][] = [["user-agent", userAgent]];
  const username = (settings.username ?? "").trim();
  const password = settings.password ?? "";
  if (username !== "") {
    if (username.includes(":")) throw new SettingsError("username must not hold a colon");
    if (password === "") throw new SettingsError("set password for the user name");
    headers.push(["authorization", basicAuth(username, password)]);
  } else if (password !== "") {
    headers.push(["authorization", `Bearer ${password}`]);
  }
  const tenant = (settings.tenantId ?? "").trim();
  if (tenant !== "") {
    if (!/^[\x21-\x7e]{1,150}$/.test(tenant) || tenant.includes("|")) {
      throw new SettingsError("tenant_id must be printable ASCII without spaces or |");
    }
    headers.push(["x-scope-orgid", tenant]);
  }
  const labels = listSetting(settings.labels);
  if (labels.length > MAX_LABELS) {
    throw new SettingsError(`labels names more than ${MAX_LABELS} attributes`);
  }
  return { url, headers, labels, structuredMetadata: settings.structuredMetadata ?? true };
}
