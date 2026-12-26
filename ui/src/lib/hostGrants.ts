/**
 * Consent-form wording for the host values a plugin asks to read: the
 * `host_env:<NAME>` and `host_file:<path>` binding tokens minted from
 * `[capabilities.host_env]` and `[capabilities.host_files]`.
 *
 * A `host_env` name `N` is never read from `N` itself: the host reads only
 * `BOOKCLERK_PLUGIN_<ID>__N`, which the operator sets for that plugin. A
 * `host_file` path (`~/…`, a named folder such as `xdg-config/…`, or an
 * absolute path) is read by the host, never inside a protected system
 * folder, and handed to the plugin read-only.
 */

/** Grant token prefix for one `[capabilities.host_env]` name. */
export const HOST_ENV_TOKEN_PREFIX = "host_env:";

/** Grant token prefix for one `[capabilities.host_files]` path. */
export const HOST_FILE_TOKEN_PREFIX = "host_file:";

/** Grant token prefix for one `[[buckets]]` binding. */
export const BUCKET_TOKEN_PREFIX = "bucket:";

/** Grant token prefix for one `[[metrics.datasets]]` binding. */
export const METRICS_TOKEN_PREFIX = "metrics:";

/** Grant token prefix for one `[[kv_namespaces]]` binding. */
export const KV_TOKEN_PREFIX = "kv:";

/** Grant token prefix for one `[[webhooks]]` row. */
export const WEBHOOK_TOKEN_PREFIX = "webhook:";

/** Grant token prefix for one `[[notifications.types]]` row. */
export const NOTIFY_TOKEN_PREFIX = "notify:";

/** Grant token prefix for one `[[webhooks]]` row the plugin answers itself. */
export const WEBHOOK_RESPOND_TOKEN_PREFIX = "webhook_respond:";

/** How the consent form shows one binding token. */
export interface BindingLabel {
  /** Text for the checkbox; the token itself for any other binding. */
  label: string;
  /** Monospace detail, such as the variable the host reads; absent for other bindings. */
  detail?: string;
}

/**
 * The host variable that carries `name` for plugin `pluginId`.
 *
 * @param pluginId - The manifest `id`, as the grant carries it.
 * @param name - A `[capabilities.host_env]` name.
 * @returns `BOOKCLERK_PLUGIN_<ID>__<NAME>` with the id upper-cased.
 */
export function hostEnvVariable(pluginId: string, name: string): string {
  return `BOOKCLERK_PLUGIN_${pluginId.toUpperCase()}__${name}`;
}

/**
 * Consent-form wording for one binding token.
 *
 * @param token - A grant `bindings` entry.
 * @param pluginId - The manifest `id`, used to name the host variable.
 * @param metricsBlobs - Blob names per metrics dataset binding, from the grant.
 * @returns The label, plus the variable, path or binding for host tokens.
 */
export function bindingLabel(
  token: string,
  pluginId: string | undefined,
  metricsBlobs?: Record<string, string[]> | null,
): BindingLabel {
  if (token.startsWith(HOST_ENV_TOKEN_PREFIX)) {
    const name = token.slice(HOST_ENV_TOKEN_PREFIX.length);
    return {
      label: `Read the value you set for ${name}`,
      detail: pluginId ? hostEnvVariable(pluginId, name) : `BOOKCLERK_PLUGIN_<ID>__${name}`,
    };
  }
  if (token.startsWith(HOST_FILE_TOKEN_PREFIX)) {
    return {
      label: "Read this file or folder (read-only)",
      detail: token.slice(HOST_FILE_TOKEN_PREFIX.length),
    };
  }
  if (token.startsWith(METRICS_TOKEN_PREFIX)) {
    const binding = token.slice(METRICS_TOKEN_PREFIX.length);
    const blobs = metricsBlobs?.[binding] ?? [];
    return {
      label:
        blobs.length > 0
          ? `Send custom metrics to your observability destinations, labelled by ${blobs.join(", ")}`
          : "Send custom metrics to your observability destinations",
      detail: binding,
    };
  }
  if (token.startsWith(BUCKET_TOKEN_PREFIX)) {
    return {
      label: "Read and write files in a folder of a storage destination",
      detail: token.slice(BUCKET_TOKEN_PREFIX.length),
    };
  }
  if (token.startsWith(KV_TOKEN_PREFIX)) {
    return {
      label: "Keep its own data in the library",
      detail: token.slice(KV_TOKEN_PREFIX.length),
    };
  }
  if (token.startsWith(WEBHOOK_TOKEN_PREFIX)) {
    return {
      label: "Receive requests that outside services send to this public address",
      detail: token.slice(WEBHOOK_TOKEN_PREFIX.length),
    };
  }
  if (token.startsWith(NOTIFY_TOKEN_PREFIX)) {
    return {
      label: "Send people of the library this type of notification",
      detail: token.slice(NOTIFY_TOKEN_PREFIX.length),
    };
  }
  if (token.startsWith(WEBHOOK_RESPOND_TOKEN_PREFIX)) {
    return {
      label: "Answer requests that an outside service sends to this webhook",
      detail: token.slice(WEBHOOK_RESPOND_TOKEN_PREFIX.length),
    };
  }
  return { label: token };
}

/**
 * The plugin's reasons for the host values it asks for, one line each.
 *
 * @param bindings - The grant's binding tokens.
 * @param hostEnvReason - The `[capabilities.host_env]` reason, if any.
 * @param hostFilesReason - The `[capabilities.host_files]` reason, if any.
 * @returns Lines to show under the bindings, empty when it asks for none.
 */
export function hostValueReasons(
  bindings: readonly string[],
  hostEnvReason?: string | null,
  hostFilesReason?: string | null,
): string[] {
  const lines: string[] = [];
  if (bindings.some((b) => b.startsWith(HOST_ENV_TOKEN_PREFIX))) {
    lines.push(`Values you set: ${hostEnvReason?.trim() || "no reason given"}`);
  }
  if (bindings.some((b) => b.startsWith(HOST_FILE_TOKEN_PREFIX))) {
    lines.push(`Files: ${hostFilesReason?.trim() || "no reason given"}`);
  }
  return lines;
}
