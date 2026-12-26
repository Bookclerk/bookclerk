/**
 * How Settings names, groups and describes the plugins of this library, and
 * how it writes one of their settings.
 *
 * @module
 */
import type {
  InstanceSettingValue,
  PluginConsentResponse,
  PluginGrant,
  PluginSettingOption,
  PluginSettingsGroup,
} from "@/lib/api";
import { consentScopesSummary } from "@/lib/consentScopes";
import { BUCKET_TOKEN_PREFIX, HOST_FILE_TOKEN_PREFIX, bindingLabel } from "@/lib/hostGrants";
import { ANY_PUBLIC_HOST } from "@/lib/networkGrant";
import { parseRows, rowsProblem } from "@/lib/settingsTable";
import { summarizeStorageSync } from "@/lib/storageSync";

/** What a plugin is for, which decides the heading it stands under. */
export type PluginKind =
  "stores" | "storage" | "players" | "details" | "database" | "access" | "monitoring" | "other";

/** The headings of the Plugins page, in order. */
export const PLUGIN_KINDS: readonly { kind: PluginKind; label: string; one: string }[] = [
  { kind: "stores", label: "Bookstores", one: "Bookstore" },
  { kind: "storage", label: "Storage", one: "Storage" },
  { kind: "players", label: "Players and notices", one: "Player or notices" },
  { kind: "details", label: "Book details", one: "Book details" },
  { kind: "database", label: "Database and search", one: "Database or search" },
  { kind: "access", label: "Reaching this library", one: "Reaching this library" },
  { kind: "monitoring", label: "Monitoring", one: "Monitoring" },
  { kind: "other", label: "Other", one: "Plugin" },
];

/** The kind each entrypoint makes a plugin, the most telling first. */
const ENTRYPOINT_KINDS: readonly (readonly [entrypoint: string, kind: PluginKind])[] = [
  ["storefront", "stores"],
  ["storage", "storage"],
  ["databaseAdapter", "database"],
  ["ai", "database"],
  ["remoteLibrary", "players"],
  ["notifier", "players"],
  ["ingress", "access"],
  ["observabilityDestination", "monitoring"],
  ["metadata", "details"],
  ["metadataFiles", "details"],
];

/** The kind of a plugin that names no telling entrypoint, by its family. */
const FAMILY_KINDS: Readonly<Record<string, PluginKind>> = {
  source: "stores",
  output: "storage",
  destination: "storage",
  database: "database",
  ingress: "access",
};

/**
 * What a plugin is for.
 *
 * @param plugin - The plugin.
 * @returns The heading it stands under.
 */
export function pluginKind(plugin: PluginSettingsGroup): PluginKind {
  const found = ENTRYPOINT_KINDS.find(([entrypoint]) => plugin.entrypoints?.includes(entrypoint));
  return found?.[1] ?? FAMILY_KINDS[plugin.family] ?? "other";
}

/**
 * The plugins under their headings.
 *
 * @param plugins - Every plugin of the settings.
 * @returns The headings that have plugins, in the page's order.
 */
export function pluginGroups(
  plugins: readonly PluginSettingsGroup[],
): { kind: PluginKind; label: string; plugins: PluginSettingsGroup[] }[] {
  return PLUGIN_KINDS.map(({ kind, label }) => ({
    kind,
    label,
    plugins: plugins.filter((plugin) => pluginKind(plugin) === kind),
  })).filter((group) => group.plugins.length > 0);
}

/**
 * What to call a plugin: the operator's name for the instance, the plugin's
 * own, or its id.
 *
 * @param plugin - The plugin.
 * @returns The name.
 */
export function pluginName(plugin: PluginSettingsGroup): string {
  return plugin.display_name?.trim() || plugin.name?.trim() || plugin.id;
}

/** An id that reads well in an address; a full plugin key does not. */
const SHORT_ID = /^[a-z0-9][a-z0-9_-]{0,63}$/i;

/**
 * How the address of a plugin's page names it: by its id where that means
 * only this one, by the instance otherwise. Two installed plugins may call
 * themselves the same.
 *
 * @param plugin - The plugin.
 * @param plugins - Every plugin of the settings.
 * @returns The last part of `/settings/plugins/<ref>`.
 */
export function pluginRef(
  plugin: PluginSettingsGroup,
  plugins: readonly PluginSettingsGroup[],
): string {
  const instance = plugin.plugin_instance_id;
  if (!instance) return plugin.id;
  const alone =
    plugin.is_default &&
    SHORT_ID.test(plugin.id) &&
    !plugins.some(
      (other) =>
        other.id === plugin.id &&
        other.plugin_instance_id !== instance &&
        other.is_default !== false,
    );
  return alone ? plugin.id : instance;
}

/**
 * The plugin an address names.
 *
 * @param plugins - Every plugin of the settings.
 * @param ref - The last part of the address.
 * @returns The plugin, or `undefined` when none answers to it.
 */
export function findPlugin(
  plugins: readonly PluginSettingsGroup[],
  ref: string,
): PluginSettingsGroup | undefined {
  return (
    plugins.find((plugin) => plugin.plugin_instance_id === ref) ??
    plugins.find((plugin) => pluginRef(plugin, plugins) === ref)
  );
}

/**
 * Tells plugins apart where the consent of each is kept.
 *
 * @param plugin - The plugin.
 * @returns Its key, or its id when it has none.
 */
export function pluginConsentKey(plugin: PluginSettingsGroup): string {
  return plugin.plugin_key ?? plugin.id;
}

/**
 * Whether a text means yes, as settings are stored.
 *
 * @param value - The stored text.
 * @returns True for `true`, `1`, `yes` and `on`.
 */
export function isYes(value: string | undefined): boolean {
  return ["1", "true", "yes", "on"].includes((value ?? "").trim().toLowerCase());
}

/**
 * The setting that says whether a database adapter is the one in use. An
 * instance has none: it is on where it is deployed.
 *
 * @param plugin - The plugin.
 * @returns The setting, or `null`.
 */
export function enabledOption(plugin: PluginSettingsGroup): PluginSettingOption | null {
  if (plugin.plugin_instance_id) return null;
  return plugin.settings.find((option) => option.key.endsWith(".enabled")) ?? null;
}

/**
 * Whether a plugin is on: deployed on this branch, by hand or by the
 * library's scheduler, or the database in use.
 *
 * @param plugin - The plugin.
 * @returns True when it is on here.
 */
export function pluginOn(plugin: PluginSettingsGroup): boolean {
  if (!plugin.plugin_instance_id) return isYes(enabledOption(plugin)?.value);
  const desired = plugin.deployment?.desired;
  return desired === "present" || desired === "placed";
}

/**
 * Whether this server has the plugin loaded now.
 *
 * @param effective - The running values of the settings.
 * @param plugin - The plugin.
 * @returns True when it is loaded.
 */
export function pluginLoaded(
  effective: Readonly<Record<string, string>> | undefined,
  plugin: PluginSettingsGroup,
): boolean {
  const id = plugin.plugin_instance_id ?? plugin.id;
  return effective?.[`runtime.${plugin.family}s.${id}.loaded`] === "true";
}

/**
 * Whether a plugin runs somewhere, as far as its deployment tells. One that
 * is on may still be starting, or may have failed to.
 *
 * @param plugin - The plugin.
 * @returns True when this branch runs it, or a branch it was placed on.
 */
export function pluginRuns(plugin: PluginSettingsGroup): boolean {
  // Only this branch's own copy says how it does; of one placed elsewhere,
  // the settings tell no more than that it was placed.
  if (plugin.placement && !pluginOn(plugin)) return plugin.placement.placed > 0;
  const status = plugin.deployment?.status;
  return status === "running" || status === "healthy";
}

/** What a plugin's row says at its end, and whether it needs the reader. */
export interface PluginState {
  /** A few words, such as `Running`. */
  label: string;
  /** The whole story, when there is more to say. */
  detail?: string;
  /** True when someone has to look. */
  trouble: boolean;
}

/** What each deployment status is called. */
const STATUS_LABELS: Readonly<Record<string, string>> = {
  materialized: "Starting",
  running: "Running",
  healthy: "Running",
  error: "Not working",
  retired: "Off",
};

/**
 * How a plugin is doing, the most pressing thing first.
 *
 * @param plugin - The plugin.
 * @param consent - Its consent, once read.
 * @param loaded - Whether this server has it loaded.
 * @returns What its row says.
 */
export function pluginState(
  plugin: PluginSettingsGroup,
  consent: PluginConsentResponse | undefined,
  loaded: boolean,
): PluginState {
  const { deployment, placement } = plugin;
  const on = pluginOn(plugin);
  if (consent?.covered === false && (on || loaded)) {
    return {
      label: "Waiting for you",
      detail: "It asks for something you have not allowed yet.",
      trouble: true,
    };
  }
  if (deployment?.status === "error") {
    return { label: "Not working", detail: deployment.detail, trouble: true };
  }
  const sync = plugin.storage_sync ? summarizeStorageSync(plugin.storage_sync) : null;
  const storage = sync?.trouble
    ? { label: SYNC_TROUBLE[sync.label] ?? sync.label, details: sync.details }
    : null;
  if (placement) {
    const all = placement.replicas === "all";
    const short = all ? Boolean(placement.detail) : placement.placed < Number(placement.replicas);
    const where = all
      ? `On ${branches(placement.placed)}`
      : `On ${placement.placed} of ${branches(Number(placement.replicas))}`;
    if (storage) {
      const details = [placement.detail, ...storage.details].filter(Boolean);
      return {
        label: `${where}. ${storage.label}`,
        detail: details.join(". ") || undefined,
        trouble: true,
      };
    }
    return { label: where, detail: placement.detail || undefined, trouble: short };
  }
  if (storage) {
    return { label: storage.label, detail: storage.details.join(". "), trouble: true };
  }
  if (!plugin.plugin_instance_id) return { label: on ? "In use" : "Not in use", trouble: false };
  if (!on) return { label: "Off", trouble: false };
  if (loaded) return { label: "Running", detail: deployment?.detail, trouble: false };
  const status = deployment?.status?.trim();
  return {
    label: status ? (STATUS_LABELS[status] ?? status) : "Starting",
    detail: deployment?.detail,
    trouble: false,
  };
}

/** Storage trouble in a reader's words, by the summary's label. */
const SYNC_TROUBLE: Readonly<Record<string, string>> = {
  "Feed gap": "Missed some changes",
  "Feed failing": "Not seeing changes",
  "Listing error": "Could not list files",
};

/**
 * A number of branches in words.
 *
 * @param count - How many.
 * @returns Such as `2 branches`.
 */
function branches(count: number): string {
  return count === 1 ? "1 branch" : `${count} branches`;
}

/** Where each kind of plugin came from. */
const PROVENANCE: Readonly<Record<string, string>> = {
  platform_bundled: "comes with Bookclerk",
  bundled: "comes with Bookclerk",
  verified_staged: "comes with Bookclerk",
  installed: "installed here",
  local_development: "from a folder on this computer",
  modified: "changed since it was installed",
};

/**
 * The line that says exactly which plugin this is.
 *
 * @param plugin - The plugin.
 * @returns Such as `s3, version 0.2.0, comes with Bookclerk`.
 */
export function pluginVersionLine(plugin: PluginSettingsGroup): string {
  const parts = [plugin.id];
  if (plugin.version) parts.push(`version ${plugin.version}`);
  if (plugin.provenance) {
    parts.push(PROVENANCE[plugin.provenance] ?? plugin.provenance.replaceAll("_", " "));
  }
  if (plugin.plugin_instance_id && plugin.is_default === false) parts.push("a second copy");
  return parts.join(", ");
}

/**
 * What is wrong with a value for a setting.
 *
 * @param option - The setting.
 * @param value - The text typed or chosen.
 * @returns The problem, or `null`.
 */
export function optionProblem(option: PluginSettingOption, value: string): string | null {
  if (option.value_type === "table") return rowsProblem(option.columns ?? [], parseRows(value));
  if (option.value_type === "boolean") return null;
  if (option.choices?.length) {
    return option.choices.some((choice) => choice.value === value) ? null : "Choose one of these.";
  }
  if (option.value_type === "number" && value.trim() && !Number.isFinite(Number(value))) {
    return "Enter a number.";
  }
  return null;
}

/**
 * What a closed row says a setting is.
 *
 * @param option - The setting.
 * @returns The value in words; a secret only says whether it is stored.
 */
export function optionShown(option: PluginSettingOption): string {
  if (option.secret) return option.secret_set ? "Stored" : "Not set";
  if (option.value_type === "table") {
    const rows = parseRows(option.value).length;
    return rows === 0 ? "None" : String(rows);
  }
  const choice = option.choices?.find((one) => one.value === option.value);
  return choice?.label ?? (option.value.trim() || "Not set");
}

/**
 * A setting's text as the plugin's document stores it.
 *
 * @param option - The setting.
 * @param value - The text typed or chosen.
 * @returns The typed value, or `null` to go back to the plugin's default.
 */
export function documentValue(
  option: PluginSettingOption,
  value: string,
): InstanceSettingValue | null {
  if (option.value_type === "table") return parseRows(value);
  if (option.value_type === "boolean") return isYes(value);
  if (!value.trim()) return null;
  return option.value_type === "number" ? Number(value) : value;
}

/** One thing a plugin may do, as its page lists it. */
export interface PluginPermission {
  /** Which icon stands beside it. */
  icon: "network" | "events" | "bindings" | "resources";
  /** Its name. */
  label: string;
  /** How far it goes. */
  detail: string;
}

/**
 * Everything a grant lets a plugin reach, in words. Nothing it was given may
 * go unsaid here, as this is what an operator checks it by.
 *
 * @param grant - What it was given, or asks for.
 * @param settings - Addresses allowed because one of its settings names them.
 * @returns One sentence for each kind of reach; `None` without any.
 */
function networkReach(grant: PluginGrant, settings: readonly string[]): string {
  if (!grant.networkMode || grant.networkMode === "deny") return "None";
  const reach: string[] = [];
  // An address named beside "any public website" can add a port or a private host.
  const named = grant.domains.filter((domain) => domain.trim() !== ANY_PUBLIC_HOST);
  const any = named.length < grant.domains.length;
  if (any) reach.push("Any public website");
  if (named.length > 0) {
    const count = any ? "Also" : `${named.length} ${named.length === 1 ? "website" : "websites"}`;
    reach.push(`${count}: ${named.join(", ")}`);
  }
  if (grant.tcp?.length) {
    const targets = grant.tcp.map(({ host, ports }) => `${host}:${ports.join(",")}`);
    reach.push(`Direct connections: ${targets.join(", ")}`);
  }
  if (grant.addressCidrs?.length) reach.push(`Address ranges: ${grant.addressCidrs.join(", ")}`);
  if (settings.length > 0) reach.push(`Named in its settings: ${settings.join(", ")}`);
  if (grant.allowUndeclaredPublicRedirects) {
    reach.push("Public websites those send it on to");
  }
  if (grant.ownUserAgentHosts?.length) {
    reach.push(`Gives its own name to: ${grant.ownUserAgentHosts.join(", ")}`);
  }
  return reach.length > 0 ? reach.join(". ") : "Allowed, with no address named";
}

/**
 * Where the operator pointed a file or storage binding.
 *
 * @param token - The binding, as the grant stores it.
 * @param consent - The plugin's consent.
 * @returns The place, or `null` when the binding was not pointed anywhere.
 */
function bindingTarget(token: string, consent: PluginConsentResponse): string | null {
  const grant = consent.existing ?? consent.request;
  if (token.startsWith(HOST_FILE_TOKEN_PREFIX)) {
    return grant.hostFileTargets?.[token.slice(HOST_FILE_TOKEN_PREFIX.length)] ?? null;
  }
  if (token.startsWith(BUCKET_TOKEN_PREFIX)) {
    const target = grant.bucketTargets?.[token.slice(BUCKET_TOKEN_PREFIX.length)];
    if (!target) return null;
    const destination = consent.bucket_destinations?.find(({ id }) => id === target.destination);
    return `${target.prefix} in ${destination?.label ?? target.destination}`;
  }
  return null;
}

/**
 * What a plugin may do, or asks to do while nothing is allowed yet.
 *
 * @param consent - Its consent.
 * @returns One entry for each part of the permission.
 */
export function pluginPermissions(consent: PluginConsentResponse): PluginPermission[] {
  const grant = consent.existing ?? consent.request;
  const { limits } = consent;
  const settings = (consent.setting_destinations ?? []).flatMap(({ state, destination }) =>
    state === "approved" && destination ? [destination] : [],
  );
  return [
    {
      icon: "network",
      label: "Network access",
      detail: networkReach(grant, settings),
    },
    ...(consent.scopes?.length
      ? [
          {
            icon: "events" as const,
            label: "What it learns and sends",
            detail: consentScopesSummary(consent.scopes, grant.scopes),
          },
        ]
      : []),
    {
      icon: "bindings",
      label: "Host bindings",
      detail:
        grant.bindings.length === 0
          ? "No files, variables or storage"
          : grant.bindings
              .map((token) => {
                const { label, detail } = bindingLabel(token, grant.pluginId, grant.metricsBlobs);
                const target = bindingTarget(token, consent);
                return `${detail ? `${label}: ${detail}` : label}${target ? `, at ${target}` : ""}`;
              })
              .join(". "),
    },
    {
      icon: "resources",
      label: "Memory and disk",
      detail: `Up to ${grant.memoryMib ?? limits.memory_mib} MB of memory and ${grant.diskMib ?? limits.disk_mib} MB of disk`,
    },
  ];
}
