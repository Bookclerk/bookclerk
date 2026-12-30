/**
 * Consent-form wording for the binding tokens a plugin's `[capabilities]`
 * tables mint: the host values it asks to read (`host_env:<NAME>`,
 * `host_file:<path>`) and the hosts its covers, pictures and samples may
 * come from (`media_host:<host>`).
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

/** Grant token prefix for one `[capabilities.media_hosts]` host. */
export const MEDIA_HOST_TOKEN_PREFIX = "media_host:";

/** Grant token for `[capabilities.gpu]`: the node's graphics card. */
export const GPU_TOKEN = "gpu";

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

/** The `reason` lines of a plugin's `[capabilities]` tables, from the grant. */
export interface CapabilityReasons {
  /** The `[capabilities.host_env]` reason, if any. */
  hostEnvReason?: string | null;
  /** The `[capabilities.host_files]` reason, if any. */
  hostFilesReason?: string | null;
  /** The `[capabilities.media_hosts]` reason, if any. */
  mediaHostsReason?: string | null;
  /** The `[capabilities.gpu]` reason, if any. */
  gpuReason?: string | null;
}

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
  if (token.startsWith(MEDIA_HOST_TOKEN_PREFIX)) {
    return {
      label: "Let Bookclerk download covers, pictures and samples from this site",
      detail: token.slice(MEDIA_HOST_TOKEN_PREFIX.length),
    };
  }
  if (token === GPU_TOKEN) {
    return {
      label: "Compute on this computer's graphics card, which opens its driver to the plugin",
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

/** What a compact list of bindings shows for one token. */
export interface BindingText {
  /** The words to show. */
  text: string;
  /** Whether `text` is a name or token, set in the monospace face. */
  mono: boolean;
}

/**
 * The one-line form of a binding token for a list with no room for both
 * the label and its detail.
 *
 * @param token - A grant `bindings` entry.
 * @param pluginId - The manifest `id`, used to name the host variable.
 * @param metricsBlobs - Blob names per metrics dataset binding, from the grant.
 * @returns The detail where the token has one, the label where it has
 *   wording of its own and nothing to name (the graphics card), and
 *   otherwise the token itself.
 */
export function bindingText(
  token: string,
  pluginId: string | undefined,
  metricsBlobs?: Record<string, string[]> | null,
): BindingText {
  const { label, detail } = bindingLabel(token, pluginId, metricsBlobs);
  if (detail !== undefined) return { text: detail, mono: true };
  return { text: label, mono: label === token };
}

/**
 * The plugin's reasons for the host values and media hosts it asks for, one
 * line each.
 *
 * @param bindings - The grant's binding tokens.
 * @param reasons - The reasons `plugin.toml` gives, as the grant carries them.
 * @returns Lines to show under the bindings, empty when it asks for none.
 */
export function hostValueReasons(
  bindings: readonly string[],
  reasons: CapabilityReasons,
): string[] {
  const lines: string[] = [];
  if (bindings.some((b) => b.startsWith(HOST_ENV_TOKEN_PREFIX))) {
    lines.push(`Values you set: ${reasons.hostEnvReason?.trim() || "no reason given"}`);
  }
  if (bindings.some((b) => b.startsWith(HOST_FILE_TOKEN_PREFIX))) {
    lines.push(`Files: ${reasons.hostFilesReason?.trim() || "no reason given"}`);
  }
  if (bindings.some((b) => b.startsWith(MEDIA_HOST_TOKEN_PREFIX))) {
    lines.push(`Covers and samples: ${reasons.mediaHostsReason?.trim() || "no reason given"}`);
  }
  if (bindings.includes(GPU_TOKEN)) {
    lines.push(`Graphics card: ${reasons.gpuReason?.trim() || "no reason given"}`);
  }
  return lines;
}
