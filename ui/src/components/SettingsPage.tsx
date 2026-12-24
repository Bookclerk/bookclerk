import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
import { ChevronDown, ChevronLeft, ChevronRight, RefreshCw } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { ErrorStatePage } from "@/components/ErrorStatePage";
import { BranchesPanel } from "@/components/BranchesPanel";
import { SharedBranchesPanel } from "@/components/SharedBranchesPanel";
import { LibraryConsentsPanel } from "@/components/LibraryConsentsPanel";
import { NodesPanel } from "@/components/NodesPanel";
import { OutputSettingsPanel } from "@/components/OutputSettingsPanel";
import { DeliverabilityPanel } from "@/components/DeliverabilityPanel";
import { GuidedSetupPanel } from "@/components/GuidedSetupPanel";
import { PlacementBadge, PlacementPanel } from "@/components/PlacementPanel";
import { RecoveryCopyReminder } from "@/components/RecoveryCopy";
import { StorageSyncBadge } from "@/components/StorageSyncBadge";
import {
  PluginConsentDialog,
  type PluginConsentGrantDraft,
} from "@/components/PluginConsentDialog";
import { CpuCoresSlider } from "@/components/CpuCoresSlider";
import { ModelPicker } from "@/components/ModelPicker";
import { DiagnosticsReportsList, DiagnosticsSharingFields } from "@/components/DiagnosticsSettings";
import { SettingsTableEditor } from "@/components/SettingsTableEditor";
import { AccountPage } from "@/components/settings/AccountPage";
import { DevicesPage } from "@/components/settings/DevicesPage";
import { FocusedRowContext, type FocusedRow } from "@/components/settings/focusedRow";
import { OtherLibrariesPage } from "@/components/settings/OtherLibrariesPage";
import { PatronPage } from "@/components/settings/PatronPage";
import { PatronsPage } from "@/components/settings/PatronsPage";
import { SettingsTitle } from "@/components/settings/rows";
import { RulesPage } from "@/components/settings/RulesPage";
import { SettingsIndex, SettingsNav } from "@/components/settings/SettingsNav";
import { SignInPage } from "@/components/settings/SignInPage";
import { usePendingRecoveries } from "@/components/settings/usePendingRecoveries";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  approvePluginConsent,
  endElevate,
  fetchPluginConsent,
  fetchPluginInstanceConfig,
  fetchSettings,
  isApiError,
  listSessions,
  listUsers,
  patchSettings,
  putPluginDeployment,
  putPluginInstanceConfig,
  revokeSession,
  type AuthSession,
  type ListedUser,
  type ListedSession,
  type PluginConsentResponse,
  type PluginDeploymentView,
  type InstanceSettingValue,
  type PluginSettingOption,
  type PluginSettingsGroup,
  signOut,
  type AuthRole,
  type SettingsResponse,
} from "@/lib/api";
import { storeIconSrc } from "@/lib/catalogTitle";
import { inAppClick } from "@/lib/links";
import {
  canSeeSettingsPage,
  pathForSettings,
  settingsAccess,
  settingsPageInfo,
  type SettingsPageId,
  type SettingsRoute,
} from "@/lib/settingsPages";
import { inexactNumberSetting, parseRows, rowsProblem } from "@/lib/settingsTable";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { useKeyChanged, useLoadOn } from "@/lib/hooks";

const FAMILY_LABELS: Record<string, string> = {
  source: "Sources",
  output: "Destinations",
  database: "Database",
  integration: "Integrations",
  other: "Other",
};

function familyLabel(family: string): string {
  const key = family.trim().toLowerCase();
  if (FAMILY_LABELS[key]) return FAMILY_LABELS[key];
  if (!key) return "Other";
  return key.charAt(0).toUpperCase() + key.slice(1);
}

const DEFAULT_DAEMON_PORT = "8787";

type ListenExposure = "localhost" | "all" | "custom";
type ListenRow = { host: string; port: string };

/**
 * The pages that edit the server's settings together, with one Save.
 *
 * Each has the line that says what it holds.
 */
const SERVER_PAGES: Partial<Record<SettingsPageId, string>> = {
  getting: "What happens when a store account has something new.",
  plugins: "The stores, storage and other parts this library is made of.",
  server: "Where this server answers, and what holds plugins in.",
  reports: "What this server shares with the people who make Bookclerk.",
};

/** The pages made of rows, which stand in two columns where there is room for them. */
const ROW_PAGES: ReadonlySet<SettingsPageId> = new Set([
  "account",
  "devices",
  "linked",
  "patrons",
  "rules",
  "signin",
]);

const ISOLATION_OPTIONS = [
  ["required", "Required"],
  ["best-effort", "Best effort"],
  ["off", "Off"],
] as const;

/** Split one `daemon.listen` entry (`127.0.0.1:8787` / `[::1]:8787`) into host + port. */
function splitDaemonListen(listen: string): ListenRow {
  const trimmed = listen.trim();
  if (!trimmed) {
    return { host: "127.0.0.1", port: DEFAULT_DAEMON_PORT };
  }
  const bracketed = trimmed.match(/^\[([^\]]+)\]:(\d+)$/);
  if (bracketed) {
    return { host: bracketed[1], port: bracketed[2] };
  }
  const idx = trimmed.lastIndexOf(":");
  if (idx > 0) {
    const host = trimmed.slice(0, idx);
    const port = trimmed.slice(idx + 1);
    if (/^\d+$/.test(port) && !host.includes(":")) {
      return { host, port };
    }
  }
  return { host: trimmed, port: DEFAULT_DAEMON_PORT };
}

/** Join host + port into a Rust `SocketAddr` string (IPv6 bracketed). */
function joinDaemonListen(host: string, port: string): string {
  const h = host.trim() || "127.0.0.1";
  const p = port.trim() || DEFAULT_DAEMON_PORT;
  const normalized =
    h.toLowerCase() === "localhost" || h.toLowerCase() === "localhost."
      ? "127.0.0.1"
      : h.replace(/^\[|\]$/g, "");
  if (normalized.includes(":")) {
    return `[${normalized}]:${p}`;
  }
  return `${normalized}:${p}`;
}

function parseListenList(raw: string): ListenRow[] {
  const parts = raw
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  if (parts.length === 0) {
    return [
      { host: "127.0.0.1", port: DEFAULT_DAEMON_PORT },
      { host: "::1", port: DEFAULT_DAEMON_PORT },
    ];
  }
  return parts.map(splitDaemonListen);
}

function detectListenExposure(rows: ListenRow[]): ListenExposure {
  if (rows.length === 2) {
    const ports = new Set(rows.map((r) => r.port.trim()));
    if (ports.size === 1) {
      const hosts = new Set(rows.map((r) => r.host.trim()));
      if (hosts.has("127.0.0.1") && hosts.has("::1")) return "localhost";
      if (hosts.has("0.0.0.0") && hosts.has("::")) return "all";
    }
  }
  return "custom";
}

function listenListFromExposure(exposure: Exclude<ListenExposure, "custom">, port: string): string {
  const p = port.trim() || DEFAULT_DAEMON_PORT;
  if (exposure === "localhost") {
    return `${joinDaemonListen("127.0.0.1", p)},${joinDaemonListen("::1", p)}`;
  }
  return `${joinDaemonListen("0.0.0.0", p)},${joinDaemonListen("::", p)}`;
}

function joinListenRows(rows: ListenRow[]): string {
  return rows
    .filter((r) => r.host.trim())
    .map((r) => joinDaemonListen(r.host, r.port))
    .join(",");
}

function daemonPortError(port: string): string | null {
  const trimmed = port.trim();
  if (!trimmed) return "Port is required";
  if (!/^\d+$/.test(trimmed)) return "Port must be a number";
  const n = Number(trimmed);
  if (n < 1 || n > 65535) return "Port must be between 1 and 65535";
  return null;
}

/** The daemon's default `library.upgrade_daily_limit`, as the input shows it. */
const DEFAULT_UPGRADE_DAILY_LIMIT = "5";

/** The highest `library.upgrade_daily_limit` the daemon accepts. */
const MAX_UPGRADE_DAILY_LIMIT = 100;

/** The saved `library.upgrade_daily_limit`, or the default when unset. */
function upgradeLimitOf(response: SettingsResponse): string {
  return response.settings["library.upgrade_daily_limit"] ?? DEFAULT_UPGRADE_DAILY_LIMIT;
}

function optionalIntegerError(value: string, label: string, min = 0, max?: number): string | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  if (!/^\d+$/.test(trimmed)) return `${label} must be a whole number`;
  const n = Number(trimmed);
  if (n < min) return `${label} must be at least ${min}`;
  if (max != null && n > max) return `${label} must be ${max} or lower`;
  return null;
}

const DEFAULT_JAIL_CPU_CORES = 0.8;
const DEFAULT_JAIL_EXTRA_PROCESSES = "2";

/** Format cores for the Settings patch body (daemon already validates/clamps). */
function coresSettingValue(cores: number | null | undefined): string {
  if (cores == null || !Number.isFinite(cores)) {
    return DEFAULT_JAIL_CPU_CORES.toFixed(2);
  }
  return cores.toFixed(2);
}

function pluginRowKey(plugin: PluginSettingsGroup): string {
  return `${plugin.family}:${plugin.plugin_instance_id ?? plugin.plugin_key ?? plugin.id}`;
}

/**
 * Key under which one option's draft value is held.
 *
 * Instance groups carry bare schema keys (`bitrate`), which collide across
 * plugins, so they are qualified by the instance id; database adapter groups
 * already carry fully qualified `config.toml` keys.
 */
function pluginValueKey(plugin: PluginSettingsGroup, option: PluginSettingOption): string {
  return plugin.plugin_instance_id ? `${plugin.plugin_instance_id}.${option.key}` : option.key;
}

/** True when the group edits a plugin instance (deployment-switched, document-backed). */
function isInstanceGroup(plugin: PluginSettingsGroup): boolean {
  return Boolean(plugin.plugin_instance_id);
}

/** Runs on this node: an operator `present` or a scheduler `placed` deployment. */
function deploymentEnabled(plugin: PluginSettingsGroup): boolean {
  const desired = plugin.deployment?.desired;
  return desired === "present" || desired === "placed";
}

function deploymentStatusLabel(deployment: PluginDeploymentView | undefined): string | null {
  const status = deployment?.status?.trim();
  if (!status) return null;
  return status.charAt(0).toUpperCase() + status.slice(1);
}

/** Converts a form string into the JSON type the instance document stores. */
function documentValue(option: PluginSettingOption, value: string): InstanceSettingValue | null {
  if (option.value_type === "table") return parseRows(value);
  if (option.value_type === "boolean") {
    const normalized = value.trim().toLowerCase();
    return (
      normalized === "1" || normalized === "true" || normalized === "yes" || normalized === "on"
    );
  }
  if (!value.trim()) return null;
  if (option.value_type === "number") return Number(value);
  return value;
}

function pluginConsentKey(plugin: PluginSettingsGroup): string {
  return plugin.plugin_key ?? plugin.id;
}

/**
 * Prefer the standard `*.enabled` knob; fall back to an "Enabled" label.
 *
 * Instance groups have no such knob: their switch is the node deployment.
 */
function findEnabledOption(plugin: PluginSettingsGroup): PluginSettingOption | null {
  if (isInstanceGroup(plugin)) return null;
  const byKey = plugin.settings.find((option) => option.key.endsWith(".enabled"));
  if (byKey) return byKey;
  return plugin.settings.find((option) => option.label.trim().toLowerCase() === "enabled") ?? null;
}

function runtimeLoadedKeys(plugin: PluginSettingsGroup): string[] {
  const plural =
    plugin.family === "source"
      ? "sources"
      : plugin.family === "integration"
        ? "integrations"
        : `${plugin.family}s`;
  const keys = [`runtime.${plural}.${plugin.id}.loaded`];
  if (plugin.plugin_instance_id) {
    keys.unshift(`runtime.${plural}.${plugin.plugin_instance_id}.loaded`);
  }
  return keys;
}

function effectiveLoaded(settings: SettingsResponse | null, plugin: PluginSettingsGroup): boolean {
  const effective = settings?.effective;
  if (!effective) return false;
  if (plugin.plugin_instance_id) {
    return effective[runtimeLoadedKeys(plugin)[0]] === "true";
  }
  return runtimeLoadedKeys(plugin).some((key) => effective[key] === "true");
}

/** Prefer the API's same-origin `logo`, then the store's icon; advance on load failure. */
function pluginLogoCandidates(plugin: PluginSettingsGroup): string[] {
  const out: string[] = [];
  const push = (url: string | undefined) => {
    const t = url?.trim();
    if (t && !out.includes(t)) out.push(t);
  };
  push(plugin.logo);
  if (plugin.family === "source" || plugin.family === "integration") {
    push(storeIconSrc(plugin.id));
  }
  return out;
}

function PluginLogo({ plugin }: { plugin: PluginSettingsGroup }) {
  const candidates = pluginLogoCandidates(plugin);
  const [index, setIndex] = useState(0);
  // Another plugin, or a new logo, tries its first candidate again.
  const logoChanged = useKeyChanged(`${plugin.family}|${plugin.id}|${plugin.logo}`);
  if (logoChanged) setIndex(0);
  const src = candidates[index];
  if (!src) {
    return (
      <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded bg-fold text-[10px] font-semibold uppercase text-ink">
        {plugin.id.slice(0, 2)}
      </div>
    );
  }
  return (
    <img
      key={src}
      src={src}
      alt=""
      className="h-7 w-7 shrink-0 rounded bg-white object-contain p-0.5"
      onError={() => setIndex((i) => i + 1)}
    />
  );
}

function ToggleRow({
  id,
  label,
  description,
  checked,
  onChange,
  disabled,
}: {
  id: string;
  label: string;
  description?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <div className="flex items-start justify-between gap-4 py-3">
      <div className="min-w-0 space-y-0.5">
        <label htmlFor={id} className="text-sm font-medium text-ink">
          {label}
        </label>
        {description ? <p className="text-xs text-ink/70">{description}</p> : null}
      </div>
      <input
        id={id}
        type="checkbox"
        className="mt-1 h-4 w-4 shrink-0 accent-teal"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
    </div>
  );
}

function FieldBlock({
  label,
  htmlFor,
  hint,
  error,
  children,
}: {
  label: string;
  htmlFor?: string;
  hint?: string;
  error?: string;
  children: ReactNode;
}) {
  return (
    <div className="space-y-1.5">
      <label htmlFor={htmlFor} className="block text-sm font-medium text-ink">
        {label}
      </label>
      {children}
      {hint && !error ? <p className="text-xs text-ink/70">{hint}</p> : null}
      {error ? (
        <p className="text-xs text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}

const selectClassName =
  "w-full rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

/**
 * Settings: the navigation with its search box, and the page the address
 * names. A phone shows the list of pages at `/settings` and one page at a
 * time under it; a wider screen shows both side by side.
 *
 * @param props - `route` is the page from the address and `onOpen` opens
 *   another; `ssoMismatch` is set when an operator sign-in through another
 *   account came back for someone else.
 */
export function SettingsPage({
  onLogout,
  onSessionExpired,
  onSessionChange,
  nav,
  role,
  session,
  route,
  ssoMismatch,
  onOpen,
}: {
  onLogout: () => void;
  onSessionExpired: () => void;
  onSessionChange?: () => void | Promise<void>;
  nav: AppNavProps;
  role?: AuthRole;
  session?: AuthSession | null;
  route: SettingsRoute;
  ssoMismatch: boolean;
  onOpen: (route: SettingsRoute) => void;
}) {
  const [settings, setSettings] = useState<SettingsResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [operatorLoadError, setOperatorLoadError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [listenExposure, setListenExposure] = useState<ListenExposure>("localhost");
  const [daemonPort, setDaemonPort] = useState(DEFAULT_DAEMON_PORT);
  const [advancedRows, setAdvancedRows] = useState<ListenRow[]>([
    { host: "127.0.0.1", port: DEFAULT_DAEMON_PORT },
    { host: "::1", port: DEFAULT_DAEMON_PORT },
  ]);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [daemonAuthEnabled, setDaemonAuthEnabled] = useState(true);
  const [autoAcquire, setAutoAcquire] = useState(false);
  const [upgradeQuality, setUpgradeQuality] = useState(false);
  const [upgradeDailyLimit, setUpgradeDailyLimit] = useState(DEFAULT_UPGRADE_DAILY_LIMIT);
  const [shareReports, setShareReports] = useState(false);
  const [shareUsage, setShareUsage] = useState(false);
  const [pluginsIsolation, setPluginsIsolation] = useState("required");
  const [mediaIsolation, setMediaIsolation] = useState("required");
  const [jailMemoryMiB, setJailMemoryMiB] = useState("");
  const [jailCpuCores, setJailCpuCores] = useState(DEFAULT_JAIL_CPU_CORES);
  const [jailExtraProcesses, setJailExtraProcesses] = useState(DEFAULT_JAIL_EXTRA_PROCESSES);
  const [pluginValues, setPluginValues] = useState<Record<string, string>>({});
  const [pluginErrors, setPluginErrors] = useState<Record<string, string>>({});
  const [consentCoverage, setConsentCoverage] = useState<Record<string, PluginConsentResponse>>({});
  /** Plugins start collapsed; keys are `${family}:${id}`. */
  const [expandedPlugins, setExpandedPlugins] = useState<Set<string>>(() => new Set());
  const [consentPrompt, setConsentPrompt] = useState<PluginConsentResponse | null>(null);
  // The dialog covers the page, so it shows its own refusal.
  const [consentError, setConsentError] = useState<string | null>(null);
  const [pendingEnable, setPendingEnable] = useState<{
    plugin: PluginSettingsGroup;
    option: PluginSettingOption | null;
  } | null>(null);
  /** Row keys whose deployment switch is in flight. */
  const [deploymentBusy, setDeploymentBusy] = useState<Set<string>>(() => new Set());
  const [consentBusy, setConsentBusy] = useState(false);
  const [operatorBaseline, setOperatorBaseline] = useState<{
    daemonListen: string;
    daemonAuthEnabled: boolean;
    autoAcquire: boolean;
    upgradeQuality: boolean;
    upgradeDailyLimit: string;
    shareReports: boolean;
    shareUsage: boolean;
    pluginsIsolation: string;
    mediaIsolation: string;
    jailMemoryMiB: string;
    jailCpuCores: number;
    jailExtraProcesses: string;
    pluginValues: Record<string, string>;
  } | null>(null);
  const [users, setUsers] = useState<ListedUser[]>([]);
  // False until the first user list arrives, so the panel shows that it is
  // loading rather than an empty list.
  const [usersLoaded, setUsersLoaded] = useState(false);
  const [usersError, setUsersError] = useState<string | null>(null);
  const [sessions, setSessions] = useState<ListedSession[]>([]);
  const [sessionsBusy, setSessionsBusy] = useState(false);
  const [sessionsError, setSessionsError] = useState<string | null>(null);

  const daemonListen =
    listenExposure === "custom"
      ? joinListenRows(advancedRows)
      : listenListFromExposure(listenExposure, daemonPort);
  const daemonListenError =
    listenExposure === "custom"
      ? advancedRows.some((r) => r.host.trim() && daemonPortError(r.port))
        ? "Each bind needs a valid port (1–65535)."
        : advancedRows.every((r) => !r.host.trim())
          ? "Add at least one listen address."
          : null
      : daemonPortError(daemonPort);
  const jailMemoryError = optionalIntegerError(jailMemoryMiB, "Memory MiB");
  const hostCpuCoresMax =
    typeof settings?.host_cpu_cores_max === "number" &&
    Number.isFinite(settings.host_cpu_cores_max) &&
    settings.host_cpu_cores_max > 0
      ? settings.host_cpu_cores_max
      : 1;
  const jailCpuError =
    jailCpuCores < 0.01 || hostCpuCoresMax < jailCpuCores
      ? `CPU cores must be between 0.01 and ${hostCpuCoresMax.toFixed(2)}`
      : null;
  const jailProcessError = optionalIntegerError(jailExtraProcesses, "Additional processes", 0, 62);
  const confinementHasErrors = Boolean(jailMemoryError || jailCpuError || jailProcessError);
  const upgradeLimitError = optionalIntegerError(
    upgradeDailyLimit,
    "Upgrades per account per day",
    1,
    MAX_UPGRADE_DAILY_LIMIT,
  );
  const access = useMemo(() => settingsAccess(role, session), [role, session]);
  const canManageOperator = access.operator;
  const showUserAdmin = access.managesPatrons;
  const showBootstrap = canManageOperator && !loading && !usersError && users.length === 0;
  const recoveries = usePendingRecoveries(showUserAdmin);
  // The bare address shows Your account beside the navigation, and so does
  // a page this session may not see (a role change, a setting turned off).
  const page: SettingsPageId =
    route.page !== null && canSeeSettingsPage(route.page, access) ? route.page : "account";
  const onServerPage = SERVER_PAGES[page] !== undefined;

  const [focusedRow, setFocusedRow] = useState<FocusedRow>({ row: null, request: 0 });
  const scroller = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLElement>(null);
  const address = pathForSettings(route);
  const shownAddress = useRef(address);
  // Each page starts at its top. Before the page's own effects, so a row
  // found by the search box still scrolls to itself.
  useLayoutEffect(() => {
    if (shownAddress.current === address) return;
    scroller.current?.scrollTo({ top: 0 });
  }, [address]);
  // On a phone the link that was pressed is gone, and with it the keyboard's
  // and the screen reader's place, so the page takes it.
  useEffect(() => {
    if (shownAddress.current === address) return;
    shownAddress.current = address;
    const active = document.activeElement;
    const lost = !(active instanceof HTMLElement) || active === document.body;
    if (lost || active.getClientRects().length === 0) content.current?.focus();
  }, [address]);

  /**
   * Opens a page.
   *
   * @param next - The page.
   * @param row - The row to open on it, from the search box.
   */
  function openPage(next: SettingsPageId, row?: string): void {
    setFocusedRow((current) => ({ row: row ?? null, request: current.request + 1 }));
    onOpen({ page: next });
  }

  const elevation =
    session?.elevated && session.user && !session.impersonating
      ? { until: sessions.find((row) => row.is_current && row.elevated)?.expires_at ?? null }
      : null;

  async function onEndElevation() {
    try {
      await endElevate();
    } catch {
      // It may have ended by itself; reading the session again shows which.
    }
    await onSessionChange?.();
  }

  const waiting = new Set<SettingsPageId>();
  if (session?.second_factor?.required && !session.second_factor.enrolled) waiting.add("account");
  if (recoveries.pending.length > 0) waiting.add("patrons");
  if (
    settings?.plugins.some(
      (plugin) =>
        deploymentEnabled(plugin) && consentCoverage[pluginConsentKey(plugin)]?.covered === false,
    )
  ) {
    waiting.add("plugins");
  }

  function buildPluginValues(nextSettings: SettingsResponse): Record<string, string> {
    const out: Record<string, string> = {};
    for (const plugin of nextSettings.plugins) {
      for (const option of plugin.settings) {
        // Secrets are never echoed back; an empty draft means "leave as stored".
        out[pluginValueKey(plugin, option)] = option.secret ? "" : option.value;
      }
    }
    return out;
  }

  async function withRequestTimeout<T>(
    promise: Promise<T>,
    label: string,
    timeoutMs = 10_000,
  ): Promise<T> {
    let timeoutHandle: ReturnType<typeof setTimeout> | undefined;
    try {
      const timeoutPromise = new Promise<never>((_, reject) => {
        timeoutHandle = setTimeout(() => {
          reject(new Error(`${label} timed out after ${Math.floor(timeoutMs / 1000)}s`));
        }, timeoutMs);
      });
      return await Promise.race([promise, timeoutPromise]);
    } finally {
      if (timeoutHandle) clearTimeout(timeoutHandle);
    }
  }

  const prefetchConsentCoverage = useCallback(async (nextSettings: SettingsResponse) => {
    const entries = await Promise.all(
      nextSettings.plugins.map(async (plugin) => {
        try {
          return [
            pluginConsentKey(plugin),
            await fetchPluginConsent(plugin.id, plugin.plugin_key),
          ] as const;
        } catch {
          return null;
        }
      }),
    );
    setConsentCoverage(
      entries.reduce<Record<string, PluginConsentResponse>>((acc, entry) => {
        if (entry) acc[entry[0]] = entry[1];
        return acc;
      }, {}),
    );
  }, []);

  function parseBooleanLike(value: string): boolean {
    const normalized = value.trim().toLowerCase();
    return (
      normalized === "1" || normalized === "true" || normalized === "yes" || normalized === "on"
    );
  }

  function pluginValidationForOption(value: string, option: PluginSettingOption): string | null {
    if (option.value_type === "boolean") {
      return null;
    }
    if (option.value_type === "table") {
      return rowsProblem(option.columns ?? [], parseRows(value));
    }
    if (option.choices?.length) {
      return option.choices.some((choice) => choice.value === value)
        ? null
        : "Choose a valid option";
    }
    if (option.value_type === "number") {
      if (!value.trim()) {
        return null;
      }
      if (Number.isNaN(Number(value))) {
        return "Enter a valid number";
      }
      return null;
    }
    return null;
  }

  function setPluginValue(
    plugin: PluginSettingsGroup,
    option: PluginSettingOption,
    nextValue: string,
  ) {
    const settingKey = pluginValueKey(plugin, option);
    setPluginValues((current) => ({
      ...current,
      [settingKey]: nextValue,
    }));
    const validation = pluginValidationForOption(nextValue, option);
    setPluginErrors((current) => {
      if (!validation) {
        const { [settingKey]: _removed, ...rest } = current;
        return rest;
      }
      return {
        ...current,
        [settingKey]: validation,
      };
    });
  }

  // The pages of the shared form that hold a value to correct. Save sends
  // them all, so any of them stops it.
  const pagesWithErrors: SettingsPageId[] = [];
  if (upgradeLimitError !== null) pagesWithErrors.push("getting");
  if (Object.keys(pluginErrors).length > 0) pagesWithErrors.push("plugins");
  if (daemonListenError !== null || confinementHasErrors) pagesWithErrors.push("server");
  const operatorHasValidationErrors = pagesWithErrors.length > 0;
  const errorElsewhere = pagesWithErrors.includes(page) ? undefined : pagesWithErrors[0];

  const pluginsByFamily = useMemo(() => {
    const buckets = new Map<string, PluginSettingsGroup[]>();
    if (!settings) {
      return buckets;
    }
    for (const plugin of settings.plugins) {
      const family = plugin.family || "other";
      const current = buckets.get(family) ?? [];
      current.push(plugin);
      buckets.set(family, current);
    }
    return buckets;
  }, [settings]);

  const operatorDirty = useMemo(() => {
    if (!operatorBaseline) {
      return false;
    }
    if (daemonListen !== operatorBaseline.daemonListen) {
      return true;
    }
    if (daemonAuthEnabled !== operatorBaseline.daemonAuthEnabled) {
      return true;
    }
    if (
      autoAcquire !== operatorBaseline.autoAcquire ||
      upgradeQuality !== operatorBaseline.upgradeQuality ||
      upgradeDailyLimit !== operatorBaseline.upgradeDailyLimit
    ) {
      return true;
    }
    if (
      shareReports !== operatorBaseline.shareReports ||
      shareUsage !== operatorBaseline.shareUsage
    ) {
      return true;
    }
    if (pluginsIsolation !== operatorBaseline.pluginsIsolation) {
      return true;
    }
    if (mediaIsolation !== operatorBaseline.mediaIsolation) {
      return true;
    }
    if (jailMemoryMiB !== operatorBaseline.jailMemoryMiB) {
      return true;
    }
    if (jailCpuCores !== operatorBaseline.jailCpuCores) {
      return true;
    }
    if (jailExtraProcesses !== operatorBaseline.jailExtraProcesses) {
      return true;
    }
    const currentKeys = Object.keys(pluginValues);
    const baselineKeys = Object.keys(operatorBaseline.pluginValues);
    if (currentKeys.length !== baselineKeys.length) {
      return true;
    }
    return currentKeys.some((key) => pluginValues[key] !== operatorBaseline.pluginValues[key]);
  }, [
    autoAcquire,
    daemonAuthEnabled,
    daemonListen,
    jailCpuCores,
    jailExtraProcesses,
    jailMemoryMiB,
    mediaIsolation,
    operatorBaseline,
    pluginValues,
    pluginsIsolation,
    shareReports,
    shareUsage,
    upgradeDailyLimit,
    upgradeQuality,
  ]);

  const read = useCallback(async () => {
    try {
      if (!canManageOperator) {
        setSettings(null);
        setPluginValues({});
        setPluginErrors({});
        setConsentCoverage({});
        setOperatorBaseline(null);
      } else {
        const nextSettings = await withRequestTimeout(fetchSettings(), "Operator settings request");
        const nextPluginValues = buildPluginValues(nextSettings);
        setSettings(nextSettings);
        const listen = nextSettings.settings["daemon.listen"] ?? "";
        const rows = parseListenList(listen);
        const exposure = detectListenExposure(rows);
        setListenExposure(exposure);
        setDaemonPort(rows[0]?.port ?? DEFAULT_DAEMON_PORT);
        setAdvancedRows(rows);
        setAdvancedOpen(exposure === "custom");
        setDaemonAuthEnabled(nextSettings.settings["daemon.auth.enabled"] === "true");
        setAutoAcquire(nextSettings.settings["library.auto_acquire"] === "true");
        setUpgradeQuality(nextSettings.settings["library.upgrade_quality"] === "true");
        setUpgradeDailyLimit(upgradeLimitOf(nextSettings));
        setShareReports(nextSettings.settings["diagnostics.share_reports"] === "true");
        setShareUsage(nextSettings.settings["diagnostics.share_usage"] === "true");
        setPluginsIsolation(nextSettings.settings["plugins.isolation"] ?? "required");
        setMediaIsolation(nextSettings.settings["media.isolation"] ?? "required");
        setJailMemoryMiB(nextSettings.settings["plugins.jail.memory_mib"] ?? "");
        setJailCpuCores(nextSettings.jail_cpu_cores ?? DEFAULT_JAIL_CPU_CORES);
        setJailExtraProcesses(
          nextSettings.settings["plugins.jail.extra_processes"] ?? DEFAULT_JAIL_EXTRA_PROCESSES,
        );
        setPluginValues(nextPluginValues);
        setPluginErrors({});
        setOperatorBaseline({
          daemonListen:
            exposure === "custom"
              ? joinListenRows(rows)
              : listenListFromExposure(exposure, rows[0]?.port ?? DEFAULT_DAEMON_PORT),
          daemonAuthEnabled: nextSettings.settings["daemon.auth.enabled"] === "true",
          autoAcquire: nextSettings.settings["library.auto_acquire"] === "true",
          upgradeQuality: nextSettings.settings["library.upgrade_quality"] === "true",
          upgradeDailyLimit: upgradeLimitOf(nextSettings),
          shareReports: nextSettings.settings["diagnostics.share_reports"] === "true",
          shareUsage: nextSettings.settings["diagnostics.share_usage"] === "true",
          pluginsIsolation: nextSettings.settings["plugins.isolation"] ?? "required",
          mediaIsolation: nextSettings.settings["media.isolation"] ?? "required",
          jailMemoryMiB: nextSettings.settings["plugins.jail.memory_mib"] ?? "",
          jailCpuCores: nextSettings.jail_cpu_cores ?? DEFAULT_JAIL_CPU_CORES,
          jailExtraProcesses:
            nextSettings.settings["plugins.jail.extra_processes"] ?? DEFAULT_JAIL_EXTRA_PROCESSES,
          pluginValues: nextPluginValues,
        });
        void prefetchConsentCoverage(nextSettings);
      }

      if (showUserAdmin) {
        try {
          setUsers(await listUsers());
        } catch (err) {
          setUsers([]);
          setUsersError(err instanceof Error ? err.message : "Patrons could not be loaded");
        }
      } else {
        setUsers([]);
      }

      try {
        setSessions(await listSessions());
      } catch (err) {
        setSessions([]);
        setSessionsError(err instanceof Error ? err.message : "Failed to load sessions");
      }
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        onSessionExpired();
        return;
      }
      setSettings(null);
      setOperatorLoadError(err instanceof Error ? err.message : "Failed to load operator settings");
      if (showUserAdmin) {
        // The user list is read after operator settings, so it was skipped;
        // say so on the Patrons page, which hides the page error.
        setUsersError(
          err instanceof Error
            ? `Patrons were not loaded: ${err.message}`
            : "Patrons were not loaded",
        );
      }
      setError(
        err instanceof Error
          ? err.message
          : "Failed to load settings. If this persists, verify bookclerkd is running.",
      );
    } finally {
      setLoading(false);
      // Also when operator settings failed before the user list was read:
      // the panel then shows an empty list beside the error, not a spinner.
      setUsersLoaded(true);
    }
  }, [canManageOperator, onSessionExpired, prefetchConsentCoverage, showUserAdmin]);

  /** Shows a read as in progress, with no earlier errors. */
  const startRead = useCallback(() => {
    setError(null);
    setOperatorLoadError(null);
    setUsersError(null);
    setSessionsError(null);
    setLoading(true);
  }, []);

  /** Reads everything again (Retry, Refresh). */
  const refresh = useCallback(() => {
    startRead();
    return read();
  }, [startRead, read]);

  // The page mounts loading. When what the read covers changes (the
  // reader's role, say), it shows as loading again while rendering, and
  // the effect reads. The key names what the read covers rather than the
  // `read` callback, whose identity also changes with its helpers.
  const readKey = `${canManageOperator}|${showUserAdmin}`;
  const readChanged = useKeyChanged(readKey);
  if (readChanged) startRead();
  useLoadOn(readKey, read);

  /**
   * Writes changed instance documents through the control-plane API.
   *
   * Each instance is read fresh for its revision, changed non-secret values are
   * merged into its stored settings (an empty string clears the key so the
   * schema default applies), and non-empty secret drafts are sealed server-side.
   */
  async function saveInstanceDocuments(): Promise<void> {
    if (!settings) return;
    const baseline = operatorBaseline?.pluginValues ?? {};
    for (const plugin of settings.plugins) {
      const instanceId = plugin.plugin_instance_id;
      if (!instanceId) continue;
      const changed = plugin.settings.filter((option) => {
        const key = pluginValueKey(plugin, option);
        return (pluginValues[key] ?? "") !== (baseline[key] ?? "");
      });
      if (changed.length === 0) continue;
      const doc = await withRequestTimeout(
        fetchPluginInstanceConfig(instanceId),
        `Read ${plugin.id} settings`,
      );
      const nextSettings: Record<string, InstanceSettingValue> = { ...doc.settings };
      const secrets: Record<string, string> = {};
      for (const option of changed) {
        const draft = pluginValues[pluginValueKey(plugin, option)] ?? "";
        if (option.secret) {
          if (draft) secrets[option.key] = draft;
          continue;
        }
        const value = documentValue(option, draft);
        if (value === null) delete nextSettings[option.key];
        else nextSettings[option.key] = value;
      }
      const inexact = inexactNumberSetting(nextSettings);
      if (inexact) {
        throw new Error(
          `${plugin.id} setting ${inexact} holds a number too large to save from this page; change it with the CLI`,
        );
      }
      await withRequestTimeout(
        putPluginInstanceConfig(instanceId, {
          expected_revision: doc.revision,
          settings: nextSettings,
          secret_refs: doc.secret_refs,
          secrets,
        }),
        `Save ${plugin.id} settings`,
      );
    }
  }

  async function saveOperatorSettings(): Promise<SettingsResponse> {
    await saveInstanceDocuments();
    const pluginUpdates = (settings?.plugins ?? [])
      .filter((plugin) => !isInstanceGroup(plugin))
      .flatMap((plugin) =>
        plugin.settings.map((option) => ({
          key: option.key,
          value: pluginValues[pluginValueKey(plugin, option)] ?? option.value,
        })),
      );
    const nextListen = daemonListen;
    return withRequestTimeout(
      patchSettings({
        settings: [
          { key: "daemon.listen", value: nextListen },
          { key: "daemon.auth.enabled", value: String(daemonAuthEnabled) },
          { key: "library.auto_acquire", value: String(autoAcquire) },
          { key: "library.upgrade_quality", value: String(upgradeQuality) },
          {
            key: "library.upgrade_daily_limit",
            value: upgradeDailyLimit.trim() || DEFAULT_UPGRADE_DAILY_LIMIT,
          },
          { key: "diagnostics.share_reports", value: String(shareReports) },
          { key: "diagnostics.share_usage", value: String(shareUsage) },
          { key: "plugins.isolation", value: pluginsIsolation },
          { key: "media.isolation", value: mediaIsolation },
          { key: "plugins.jail.memory_mib", value: jailMemoryMiB.trim() },
          { key: "plugins.jail.cpu_cores", value: coresSettingValue(jailCpuCores) },
          {
            key: "plugins.jail.extra_processes",
            value: jailExtraProcesses.trim() || DEFAULT_JAIL_EXTRA_PROCESSES,
          },
          ...pluginUpdates,
        ],
      }),
      "Save operator settings",
    );
  }

  function applySavedSettings(next: SettingsResponse, nextListenFallback: string) {
    const nextPluginValues = buildPluginValues(next);
    setSettings(next);
    const savedListen = next.settings["daemon.listen"] ?? nextListenFallback;
    const rows = parseListenList(savedListen);
    const exposure = detectListenExposure(rows);
    setListenExposure(exposure);
    setDaemonPort(rows[0]?.port ?? DEFAULT_DAEMON_PORT);
    setAdvancedRows(rows);
    setAdvancedOpen(exposure === "custom");
    setPluginsIsolation(next.settings["plugins.isolation"] ?? "required");
    setMediaIsolation(next.settings["media.isolation"] ?? "required");
    setJailMemoryMiB(next.settings["plugins.jail.memory_mib"] ?? "");
    setJailCpuCores(next.jail_cpu_cores ?? DEFAULT_JAIL_CPU_CORES);
    setJailExtraProcesses(
      next.settings["plugins.jail.extra_processes"] ?? DEFAULT_JAIL_EXTRA_PROCESSES,
    );
    setPluginValues(nextPluginValues);
    setPluginErrors({});
    setOperatorBaseline({
      daemonListen:
        exposure === "custom"
          ? joinListenRows(rows)
          : listenListFromExposure(exposure, rows[0]?.port ?? DEFAULT_DAEMON_PORT),
      daemonAuthEnabled: next.settings["daemon.auth.enabled"] === "true",
      autoAcquire: next.settings["library.auto_acquire"] === "true",
      upgradeQuality: next.settings["library.upgrade_quality"] === "true",
      upgradeDailyLimit: upgradeLimitOf(next),
      shareReports: next.settings["diagnostics.share_reports"] === "true",
      shareUsage: next.settings["diagnostics.share_usage"] === "true",
      pluginsIsolation: next.settings["plugins.isolation"] ?? "required",
      mediaIsolation: next.settings["media.isolation"] ?? "required",
      jailMemoryMiB: next.settings["plugins.jail.memory_mib"] ?? "",
      jailCpuCores: next.jail_cpu_cores ?? DEFAULT_JAIL_CPU_CORES,
      jailExtraProcesses:
        next.settings["plugins.jail.extra_processes"] ?? DEFAULT_JAIL_EXTRA_PROCESSES,
      pluginValues: nextPluginValues,
    });
    void prefetchConsentCoverage(next);
  }

  async function promptConsentForPlugin(pluginId: string, fallbackSummary?: string[]) {
    setPendingEnable(null);
    try {
      const consent = await fetchPluginConsent(pluginId);
      setConsentPrompt(consent);
    } catch {
      setConsentPrompt({
        plugin_id: pluginId,
        plugin_key: "",
        provenance: "",
        runtime: "native",
        request: {
          pluginId,
          entrypoints: [],
          scopes: [],
          jobs: [],
          networkMode: "deny",
          domains: [],
          bindings: [],
          compatibilityFlags: [],
          approvedAt: "",
        },
        covered: false,
        summary: fallbackSummary?.length
          ? fallbackSummary
          : [
              `Plugin: ${pluginId}`,
              "Approve network mode, bindings, and disk budget before enabling.",
              "Workerd guests also enforce domain allowlists and isolate CPU/subrequest budgets.",
              "Native guests use OS-jail allow-or-deny for network (no hostname filter).",
            ],
        limits: {
          cpu_ms: 30000,
          subrequests: 50,
          max_cpu_ms: 120000,
          max_subrequests: 1000,
          disk_mib: 512,
          max_disk_mib: 4096,
          memory_mib: 512,
          max_memory_mib: 4096,
          cpu_cores: 0.8,
          max_cpu_cores: 1,
          jail_cpu_cores: 0.8,
          extra_processes: 2,
          max_extra_processes: 62,
          known_bindings: [
            "config",
            "secrets",
            "plugin_kv",
            "work_fs",
            "oauth",
            "sockets",
            "webhooks",
          ],
        },
      });
    }
  }

  /** Reloads the Settings snapshot after an immediate (non-form) write. */
  async function reloadSettings() {
    const next = await withRequestTimeout(fetchSettings(), "Reload settings");
    applySavedSettings(next, daemonListen);
  }

  /**
   * Flips this node's deployment of an instance and reloads the snapshot.
   *
   * The write is immediate (not part of the Save form): enablement is a
   * library fact, not a draft value.
   */
  async function setDeployment(plugin: PluginSettingsGroup, desired: "present" | "absent") {
    const instanceId = plugin.plugin_instance_id;
    const nodeId = settings?.effective?.["node.id"];
    if (!instanceId || !nodeId) {
      setError("This node has no identity yet; retry after bookclerkd finishes starting.");
      return;
    }
    const rowKey = pluginRowKey(plugin);
    setDeploymentBusy((current) => new Set(current).add(rowKey));
    setError(null);
    try {
      await withRequestTimeout(
        putPluginDeployment(instanceId, nodeId, desired, plugin.deployment?.revision),
        `${desired === "present" ? "Deploy" : "Undeploy"} ${plugin.id}`,
      );
      const next = await withRequestTimeout(fetchSettings(), "Reload settings");
      applySavedSettings(next, daemonListen);
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        onSessionExpired();
        return;
      }
      if (isApiError(err) && err.code === "consent_required" && err.pluginId) {
        await promptConsentForPlugin(err.pluginId, err.summary);
        setPendingEnable({ plugin, option: null });
        return;
      }
      setError(err instanceof Error ? err.message : "Failed to update plugin deployment");
    } finally {
      setDeploymentBusy((current) => {
        const next = new Set(current);
        next.delete(rowKey);
        return next;
      });
    }
  }

  async function onPluginEnabledChange(
    plugin: PluginSettingsGroup,
    option: PluginSettingOption | null,
    checked: boolean,
  ) {
    if (!checked) {
      if (option) setPluginValue(plugin, option, "false");
      else await setDeployment(plugin, "absent");
      return;
    }
    setError(null);
    if (option) {
      setPluginErrors((current) => {
        const { [pluginValueKey(plugin, option)]: _removed, ...rest } = current;
        return rest;
      });
    }
    try {
      const consent =
        consentCoverage[pluginConsentKey(plugin)] ??
        (await fetchPluginConsent(plugin.id, plugin.plugin_key));
      setConsentCoverage((current) => ({ ...current, [pluginConsentKey(plugin)]: consent }));
      if (consent.covered) {
        if (option) setPluginValue(plugin, option, "true");
        else await setDeployment(plugin, "present");
        return;
      }
      setPendingEnable({ plugin, option });
      setConsentPrompt(consent);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load plugin consent");
    }
  }

  async function onOperatorSave(e: FormEvent) {
    e.preventDefault();
    if (!operatorDirty || operatorHasValidationErrors) {
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const next = await saveOperatorSettings();
      applySavedSettings(next, daemonListen);
      setConsentPrompt(null);
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        onSessionExpired();
        return;
      }
      if (isApiError(err) && err.code === "consent_required" && err.pluginId) {
        await promptConsentForPlugin(err.pluginId, err.summary);
        setError(null);
        return;
      }
      setError(err instanceof Error ? err.message : "Failed to save operator settings");
    } finally {
      setSaving(false);
    }
  }

  async function onConsentApprove(grant: PluginConsentGrantDraft) {
    if (!consentPrompt) return;
    setConsentBusy(true);
    setError(null);
    setConsentError(null);
    let stored = false;
    try {
      const { settingDestinations, turnOff, ...grantFields } = grant;
      const approved = await approvePluginConsent(
        consentPrompt.plugin_id,
        grantFields,
        consentPrompt.plugin_key,
        settingDestinations,
        turnOff,
      );
      setConsentCoverage((current) => ({
        ...current,
        [consentPrompt.plugin_key || consentPrompt.plugin_id]: approved,
      }));
      stored = true;
      const pending = turnOff ? null : pendingEnable;
      setConsentPrompt(null);
      setPendingEnable(null);
      if (pending?.option) {
        setPluginValue(pending.plugin, pending.option, "true");
      } else if (pending) {
        await setDeployment(pending.plugin, "present");
      }
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        onSessionExpired();
        return;
      }
      if (isApiError(err) && err.code === "consent_required" && err.pluginId) {
        await promptConsentForPlugin(err.pluginId, err.summary);
        return;
      }
      const message = err instanceof Error ? err.message : "Failed to approve plugin permissions";
      if (stored) {
        setError(message);
      } else {
        setConsentError(message);
      }
    } finally {
      setConsentBusy(false);
    }
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  async function reloadUsers() {
    if (!showUserAdmin) return;
    setUsersError(null);
    setUsers(await listUsers());
  }

  async function reloadSessions() {
    setSessionsError(null);
    setSessions(await listSessions());
  }

  async function onRefreshSessions() {
    setSessionsBusy(true);
    try {
      await reloadSessions();
    } catch (err) {
      setSessionsError(err instanceof Error ? err.message : "Failed to load sessions");
    } finally {
      setSessionsBusy(false);
    }
  }

  async function onRevokeSession(id: number) {
    setSessionsBusy(true);
    setSessionsError(null);
    try {
      await revokeSession(id);
      await Promise.all([reloadSessions(), onSessionChange?.()]);
    } catch (err) {
      setSessionsError(err instanceof Error ? err.message : "Session revoke failed");
    } finally {
      setSessionsBusy(false);
    }
  }

  async function onRevokeOtherSessions() {
    const others = sessions.filter((row) => !row.is_current);
    if (others.length === 0) return;
    setSessionsBusy(true);
    setSessionsError(null);
    try {
      // Each revoke is its own request; none depends on another.
      await Promise.all(others.map((row) => revokeSession(row.id)));
      await Promise.all([reloadSessions(), onSessionChange?.()]);
    } catch (err) {
      setSessionsError(err instanceof Error ? err.message : "Session revoke failed");
    } finally {
      setSessionsBusy(false);
    }
  }

  function renderPluginOption(plugin: PluginSettingsGroup, option: PluginSettingOption) {
    const valueKey = pluginValueKey(plugin, option);
    const fieldId = `${plugin.family}-${plugin.plugin_instance_id ?? plugin.id}-${option.key}`;
    const value = pluginValues[valueKey] ?? (option.secret ? "" : option.value);
    const error = pluginErrors[valueKey];

    if (option.value_type === "boolean") {
      return (
        <ToggleRow
          key={fieldId}
          id={fieldId}
          label={option.label}
          checked={parseBooleanLike(value)}
          onChange={(checked) => setPluginValue(plugin, option, String(checked))}
        />
      );
    }

    if (option.secret) {
      return (
        <FieldBlock
          key={fieldId}
          label={option.label}
          htmlFor={fieldId}
          error={error}
          hint={
            option.secret_set
              ? "Stored and hidden. Enter a value to replace it."
              : "Not set. Sealed on save; never shown again."
          }
        >
          <Input
            id={fieldId}
            type="password"
            autoComplete="new-password"
            placeholder={option.secret_set ? "••••••••" : ""}
            value={value}
            onChange={(e) => setPluginValue(plugin, option, e.target.value)}
          />
        </FieldBlock>
      );
    }

    if (option.value_type === "table") {
      return (
        <SettingsTableEditor
          key={fieldId}
          id={fieldId}
          label={option.label}
          columns={option.columns ?? []}
          value={value}
          error={error}
          onChange={(next) => setPluginValue(plugin, option, next)}
        />
      );
    }

    if (plugin.models && option.key === plugin.models.setting) {
      return (
        <ModelPicker
          key={fieldId}
          id={fieldId}
          label={option.label}
          models={plugin.models}
          value={value}
          error={error}
          onChange={(next) => setPluginValue(plugin, option, next)}
        />
      );
    }

    if (option.choices?.length) {
      return (
        <FieldBlock key={fieldId} label={option.label} htmlFor={fieldId} error={error}>
          <select
            id={fieldId}
            value={value}
            onChange={(e) => setPluginValue(plugin, option, e.target.value)}
            className={selectClassName}
          >
            {option.choices.map((choice) => (
              <option key={`${option.key}-${choice.value}`} value={choice.value}>
                {choice.label}
              </option>
            ))}
          </select>
        </FieldBlock>
      );
    }

    return (
      <FieldBlock key={fieldId} label={option.label} htmlFor={fieldId} error={error}>
        <Input
          id={fieldId}
          type={option.value_type === "number" ? "number" : "text"}
          value={value}
          onChange={(e) => setPluginValue(plugin, option, e.target.value)}
        />
      </FieldBlock>
    );
  }

  /** The page itself, without the ones made of the server's settings form. */
  function renderPage(): ReactNode {
    switch (page) {
      case "account":
        return (
          <AccountPage
            key={session?.user?.id ?? "operator"}
            session={session ?? null}
            elevatedUntil={elevation?.until ?? null}
            ssoMismatch={ssoMismatch}
            onSessionChange={onSessionChange}
            onDeleted={async () => {
              // The account and its sessions are gone, so a sign-out that
              // fails here is not a failed deletion.
              await signOut().catch(() => undefined);
              onLogout();
            }}
          />
        );
      case "devices":
        return (
          <DevicesPage
            ownAccount={access.ownAccount}
            sessions={sessions}
            busy={sessionsBusy}
            error={sessionsError}
            onRefresh={() => void onRefreshSessions()}
            onRevoke={(id) => void onRevokeSession(id)}
            onRevokeOthers={() => void onRevokeOtherSessions()}
          />
        );
      case "linked":
        return <OtherLibrariesPage access={access} onSessionExpired={onSessionExpired} />;
      case "patrons":
        return route.patronId === undefined ? (
          <PatronsPage
            users={users}
            setUsers={setUsers}
            loading={!usersLoaded}
            loadError={usersError}
            firstOwner={showBootstrap}
            session={session ?? null}
            recoveries={recoveries}
            onOpenPatron={(patronId) => onOpen({ page: "patrons", patronId })}
            onUsersChanged={reloadUsers}
          />
        ) : (
          <PatronPage
            key={route.patronId}
            patronId={route.patronId}
            users={users}
            setUsers={setUsers}
            loading={!usersLoaded}
            loadError={usersError}
            access={access}
            session={session ?? null}
            onOpenPatrons={() => onOpen({ page: "patrons" })}
            onSessionChange={onSessionChange}
            onUsersChanged={reloadUsers}
          />
        );
      case "rules":
        return <RulesPage access={access} />;
      case "signin":
        return <SignInPage access={access} />;
      case "files":
        return (
          <>
            <SettingsTitle title="Files and names">
              How a book is saved, everywhere it is stored.
            </SettingsTitle>
            <OutputSettingsPanel onSessionExpired={onSessionExpired} />
          </>
        );
      case "branches":
        return (
          <>
            <SettingsTitle title="Branches">
              The places this library runs, and the libraries this server is a branch of.
            </SettingsTitle>
            {access.hasNodes ? <NodesPanel onSessionExpired={onSessionExpired} /> : null}
            {access.ownsLibrary ? (
              <>
                <BranchesPanel
                  onSessionExpired={onSessionExpired}
                  canAddOwn={role !== "operator" && Boolean(session?.user)}
                />
                <SharedBranchesPanel
                  onSessionExpired={onSessionExpired}
                  canRemove={access.operator}
                />
              </>
            ) : null}
            {access.sharesBranch ? (
              <LibraryConsentsPanel
                onSessionExpired={onSessionExpired}
                sharingOnly={!access.operator}
              />
            ) : null}
          </>
        );
      case "getting":
      case "plugins":
      case "server":
      case "reports":
        return (
          <SettingsTitle
            title={settingsPageInfo(page).label}
            actions={
              <Button
                type="button"
                variant="secondary"
                onClick={() => void refresh()}
                disabled={loading || saving}
              >
                <RefreshCw className="h-4 w-4" aria-hidden />
                Refresh
              </Button>
            }
          >
            {SERVER_PAGES[page]}
          </SettingsTitle>
        );
    }
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      {/* A size container, so the navigation can be as tall as what shows. */}
      <div ref={scroller} className="min-h-0 flex-1 overflow-auto [container-type:size]">
        <div
          className={cn("flex w-full px-4 py-5 sm:px-5 md:gap-8 md:py-7 lg:gap-14", pageWidthClass)}
        >
          <div className="sticky top-7 hidden max-h-[calc(100cqh-3.5rem)] w-59 shrink-0 self-start overflow-y-auto md:block">
            <SettingsNav
              current={page}
              access={access}
              waiting={waiting}
              elevation={elevation}
              onEndElevation={() => void onEndElevation()}
              onOpen={openPage}
            />
          </div>
          {route.page === null ? (
            <div className="min-w-0 flex-1 md:hidden">
              <SettingsIndex
                access={access}
                waiting={waiting}
                elevation={elevation}
                onEndElevation={() => void onEndElevation()}
                onOpen={openPage}
              />
            </div>
          ) : null}
          <main
            ref={content}
            tabIndex={-1}
            className={cn(
              "@container min-w-0 flex-1 outline-none",
              route.page === null && "hidden md:block",
            )}
          >
            {route.page !== null && route.patronId === undefined ? (
              <a
                href={pathForSettings({ page: null })}
                onClick={inAppClick(() => onOpen({ page: null }))}
                className="-ml-1 mb-1 inline-flex min-h-10 items-center gap-1 rounded-sm pr-3 text-base font-semibold text-ink hover:text-teal-text focus-visible:outline-2 focus-visible:outline-teal md:hidden"
              >
                <ChevronLeft className="h-5 w-5" aria-hidden />
                Settings
              </a>
            ) : null}
            <div
              className={cn(
                "flex flex-col",
                ROW_PAGES.has(page)
                  ? "gap-6.5 @min-[80rem]:block @min-[80rem]:columns-2 @min-[80rem]:gap-16 @min-[80rem]:[&>*]:mb-6.5 @min-[80rem]:[&>*]:break-inside-avoid @min-[80rem]:[&>*:first-child]:[column-span:all]"
                  : "gap-8",
              )}
            >
              {error && !access.operator ? (
                <ErrorStatePage
                  title="Settings request failed"
                  message={error}
                  onRetry={() => void refresh()}
                />
              ) : null}

              <FocusedRowContext value={focusedRow}>{renderPage()}</FocusedRowContext>

              {page === "server" ? <RecoveryCopyReminder canSave /> : null}

              {onServerPage ? (
                loading ? (
                  <p className="text-sm text-ink/70">Loading operator settings…</p>
                ) : settings ? (
                  <form
                    id="operator-settings-form"
                    className="flex flex-col gap-10"
                    onSubmit={(e) => void onOperatorSave(e)}
                  >
                    {error ? (
                      <p className="text-sm font-medium text-brick-text" role="alert">
                        {error}
                      </p>
                    ) : null}

                    {page === "getting" ? (
                      <section className="space-y-3">
                        <div className="divide-y divide-ink/10 bg-card px-3">
                          <ToggleRow
                            id="auto-acquire"
                            label="Auto acquire"
                            description="Acquire pending titles after scans without a manual trigger."
                            checked={autoAcquire}
                            onChange={setAutoAcquire}
                          />
                          <ToggleRow
                            id="upgrade-quality"
                            label="Upgrade quality automatically"
                            description="Once a day, ask each store whether it now offers a better file for books you hold, and download it in place of the old one."
                            checked={upgradeQuality}
                            onChange={setUpgradeQuality}
                          />
                        </div>
                        {upgradeQuality ? (
                          <FieldBlock
                            label="Upgrades per account per day"
                            htmlFor="upgrade-daily-limit"
                            hint={`Most books one store account downloads again each day (1 to ${MAX_UPGRADE_DAILY_LIMIT}).`}
                            error={upgradeLimitError ?? undefined}
                          >
                            <Input
                              id="upgrade-daily-limit"
                              type="number"
                              min={1}
                              max={MAX_UPGRADE_DAILY_LIMIT}
                              value={upgradeDailyLimit}
                              onChange={(e) => setUpgradeDailyLimit(e.target.value)}
                              placeholder={DEFAULT_UPGRADE_DAILY_LIMIT}
                            />
                          </FieldBlock>
                        ) : null}
                      </section>
                    ) : null}

                    {page === "server" ? (
                      <>
                        <section className="space-y-3">
                          <div className="space-y-1">
                            <h2 className="text-lg font-semibold text-ink">Daemon</h2>
                            <p className="text-sm text-ink/70">
                              How bookclerkd listens and whether operator auth is required.
                            </p>
                          </div>
                          <div className="divide-y divide-ink/10 bg-card px-3">
                            <div className="space-y-4 py-3">
                              <div className="space-y-2">
                                <p className="text-sm font-medium text-ink">Listen on</p>
                                <div className="flex flex-wrap gap-2">
                                  {(
                                    [
                                      ["localhost", "Localhost"],
                                      ["all", "All interfaces"],
                                    ] as const
                                  ).map(([id, label]) => (
                                    <Button
                                      key={id}
                                      type="button"
                                      variant={listenExposure === id ? "secondary" : "ghost"}
                                      className="px-3 py-1.5 text-sm"
                                      onClick={() => {
                                        setListenExposure(id);
                                        setAdvancedOpen(false);
                                        const p = daemonPort.trim() || DEFAULT_DAEMON_PORT;
                                        setAdvancedRows(
                                          id === "localhost"
                                            ? [
                                                { host: "127.0.0.1", port: p },
                                                { host: "::1", port: p },
                                              ]
                                            : [
                                                { host: "0.0.0.0", port: p },
                                                { host: "::", port: p },
                                              ],
                                        );
                                      }}
                                    >
                                      {label}
                                    </Button>
                                  ))}
                                  {listenExposure === "custom" ? (
                                    <Badge className="bg-ink/5 text-ink/70 normal-case tracking-normal">
                                      Custom
                                    </Badge>
                                  ) : null}
                                </div>
                                <p className="text-xs text-ink/70">
                                  Localhost binds both 127.0.0.1 and ::1. All interfaces binds
                                  0.0.0.0 and ::. The tray opens {"http://localhost:<port>"}.
                                </p>
                              </div>

                              {listenExposure !== "custom" ? (
                                <FieldBlock
                                  label="Port"
                                  htmlFor="daemon-port"
                                  error={daemonListenError ?? undefined}
                                >
                                  <Input
                                    id="daemon-port"
                                    className="max-w-[8rem]"
                                    inputMode="numeric"
                                    value={daemonPort}
                                    onChange={(e) => {
                                      const p = e.target.value;
                                      setDaemonPort(p);
                                      setAdvancedRows((rows) =>
                                        rows.map((r) => ({ ...r, port: p || DEFAULT_DAEMON_PORT })),
                                      );
                                    }}
                                    placeholder={DEFAULT_DAEMON_PORT}
                                    autoComplete="off"
                                    spellCheck={false}
                                  />
                                </FieldBlock>
                              ) : null}

                              <details
                                className="rounded-md border border-ink/10 bg-paper/40"
                                open={advancedOpen}
                                onToggle={(e) => setAdvancedOpen(e.currentTarget.open)}
                              >
                                <summary className="cursor-pointer px-3 py-2 text-sm font-medium text-ink">
                                  Advanced bind addresses
                                </summary>
                                <div className="space-y-3 border-t border-ink/10 px-3 py-3">
                                  <p className="text-xs text-ink/70">
                                    Bind each address separately. Editing here switches to a custom
                                    listen list.
                                  </p>
                                  {advancedRows.map((row, index) => (
                                    <div
                                      key={`listen-row-${index}`}
                                      className="grid gap-2 sm:grid-cols-[minmax(0,1fr)_7rem_auto]"
                                    >
                                      <Input
                                        aria-label={`Listen address ${index + 1}`}
                                        value={row.host}
                                        onChange={(e) => {
                                          const host = e.target.value;
                                          setListenExposure("custom");
                                          setAdvancedRows((rows) =>
                                            rows.map((r, i) => (i === index ? { ...r, host } : r)),
                                          );
                                        }}
                                        placeholder="127.0.0.1"
                                        autoComplete="off"
                                        spellCheck={false}
                                      />
                                      <Input
                                        aria-label={`Listen port ${index + 1}`}
                                        inputMode="numeric"
                                        value={row.port}
                                        onChange={(e) => {
                                          const port = e.target.value;
                                          setListenExposure("custom");
                                          setAdvancedRows((rows) =>
                                            rows.map((r, i) => (i === index ? { ...r, port } : r)),
                                          );
                                        }}
                                        placeholder={DEFAULT_DAEMON_PORT}
                                        autoComplete="off"
                                        spellCheck={false}
                                      />
                                      <Button
                                        type="button"
                                        variant="ghost"
                                        className="px-2"
                                        disabled={advancedRows.length <= 1}
                                        onClick={() => {
                                          setListenExposure("custom");
                                          setAdvancedRows((rows) =>
                                            rows.filter((_, i) => i !== index),
                                          );
                                        }}
                                      >
                                        Remove
                                      </Button>
                                    </div>
                                  ))}
                                  {daemonListenError && listenExposure === "custom" ? (
                                    <p className="text-xs text-brick-text" role="alert">
                                      {daemonListenError}
                                    </p>
                                  ) : null}
                                  <Button
                                    type="button"
                                    variant="secondary"
                                    className="text-sm"
                                    onClick={() => {
                                      setListenExposure("custom");
                                      setAdvancedRows((rows) => [
                                        ...rows,
                                        {
                                          host: "",
                                          port: rows[0]?.port || DEFAULT_DAEMON_PORT,
                                        },
                                      ]);
                                    }}
                                  >
                                    Add address
                                  </Button>
                                </div>
                              </details>

                              <p className="text-xs text-ink/70">
                                Saves as{" "}
                                <span className="font-mono text-ink/70">{daemonListen}</span>
                              </p>
                            </div>
                            <ToggleRow
                              id="daemon-auth"
                              label="Require operator auth"
                              description="When off, the control plane accepts unauthenticated requests."
                              checked={daemonAuthEnabled}
                              onChange={setDaemonAuthEnabled}
                            />
                          </div>
                        </section>

                        <section className="space-y-3">
                          <div className="space-y-1">
                            <h2 className="text-lg font-semibold text-ink">Confinement</h2>
                            <p className="text-sm text-ink/70">
                              Host isolation policy for plugins and media workers.
                            </p>
                          </div>
                          <div className="grid gap-4 bg-card px-3 py-3 sm:grid-cols-2">
                            <FieldBlock label="Plugin isolation" htmlFor="plugins-isolation">
                              <select
                                id="plugins-isolation"
                                value={pluginsIsolation}
                                onChange={(e) => setPluginsIsolation(e.target.value)}
                                className={selectClassName}
                              >
                                {ISOLATION_OPTIONS.map(([value, label]) => (
                                  <option key={value} value={value}>
                                    {label}
                                  </option>
                                ))}
                              </select>
                            </FieldBlock>
                            <FieldBlock label="Media isolation" htmlFor="media-isolation">
                              <select
                                id="media-isolation"
                                value={mediaIsolation}
                                onChange={(e) => setMediaIsolation(e.target.value)}
                                className={selectClassName}
                              >
                                {ISOLATION_OPTIONS.map(([value, label]) => (
                                  <option key={value} value={value}>
                                    {label}
                                  </option>
                                ))}
                              </select>
                            </FieldBlock>
                            <FieldBlock
                              label="Jail memory MiB"
                              htmlFor="plugins-jail-memory"
                              hint="Leave empty for the platform default."
                              error={jailMemoryError ?? undefined}
                            >
                              <Input
                                id="plugins-jail-memory"
                                type="number"
                                min={0}
                                value={jailMemoryMiB}
                                onChange={(e) => setJailMemoryMiB(e.target.value)}
                                placeholder="default"
                              />
                            </FieldBlock>
                            <FieldBlock
                              label="Jail CPU cores"
                              htmlFor="plugins-jail-cpu"
                              hint="Per-jail ceiling in cores (two decimals; 1.00 = one logical CPU). Defaults to 0.80. Idle guests do not reserve CPU."
                              error={jailCpuError ?? undefined}
                            >
                              <div className="flex flex-col gap-2">
                                <CpuCoresSlider
                                  id="plugins-jail-cpu"
                                  value={jailCpuCores}
                                  onChange={(cores) => setJailCpuCores(cores)}
                                  hostMaxCores={hostCpuCoresMax}
                                  disabled={false}
                                />
                                <Button
                                  type="button"
                                  variant="ghost"
                                  className="self-start px-0 text-xs text-ink/70"
                                  onClick={() => setJailCpuCores(DEFAULT_JAIL_CPU_CORES)}
                                >
                                  Reset to default (0.80)
                                </Button>
                              </div>
                            </FieldBlock>
                            <FieldBlock
                              label="Additional processes"
                              htmlFor="plugins-jail-processes"
                              hint="Ceiling on extra processes/threads beyond each guest’s launcher overhead (native default 2; workerd headroom is host-managed)."
                              error={jailProcessError ?? undefined}
                            >
                              <Input
                                id="plugins-jail-processes"
                                type="number"
                                min={0}
                                max={62}
                                value={jailExtraProcesses}
                                onChange={(e) => setJailExtraProcesses(e.target.value)}
                                placeholder={DEFAULT_JAIL_EXTRA_PROCESSES}
                              />
                            </FieldBlock>
                          </div>
                        </section>
                      </>
                    ) : null}

                    {page === "reports" ? (
                      <section className="space-y-3">
                        <p className="text-sm text-ink/70">Both are off until you turn them on.</p>
                        <div className="divide-y divide-ink/10 bg-card px-3">
                          <DiagnosticsSharingFields
                            idPrefix="settings"
                            shareReports={shareReports}
                            shareUsage={shareUsage}
                            onChange={(reports, usage) => {
                              setShareReports(reports);
                              setShareUsage(usage);
                            }}
                          />
                        </div>
                        <div className="space-y-1">
                          <h2 className="text-lg font-semibold text-ink">Reports sent</h2>
                        </div>
                        <div className="bg-card px-3">
                          <DiagnosticsReportsList />
                        </div>
                      </section>
                    ) : null}

                    {page === "plugins" ? (
                      <section className="space-y-5">
                        <p className="text-sm text-ink/70">
                          Deployed means the plugin runs on this branch. Its settings are kept in
                          the database.
                        </p>

                        {pluginsByFamily.size === 0 ? (
                          <p className="text-sm text-ink/70">No plugins discovered.</p>
                        ) : (
                          Array.from(pluginsByFamily.entries()).map(([family, plugins]) => (
                            <div key={family} className="space-y-2">
                              <h2 className="text-sm font-semibold text-ink/70">
                                {familyLabel(family)}
                              </h2>
                              {family === "database" ? (
                                <p className="text-sm text-ink/70">
                                  To change the active database, stop every writer and follow the
                                  offline cutover instructions in the server guide.
                                </p>
                              ) : null}
                              <ul className="divide-y divide-ink/10 bg-card">
                                {plugins.map((plugin) => {
                                  const rowKey = pluginRowKey(plugin);
                                  const expanded = expandedPlugins.has(rowKey);
                                  const enabledOption = findEnabledOption(plugin);
                                  const instanceGroup = isInstanceGroup(plugin);
                                  const enabled = enabledOption
                                    ? parseBooleanLike(
                                        pluginValues[pluginValueKey(plugin, enabledOption)] ??
                                          enabledOption.value,
                                      )
                                    : instanceGroup
                                      ? deploymentEnabled(plugin)
                                      : null;
                                  const detailSettings = plugin.settings.filter(
                                    (option) => option.key !== enabledOption?.key,
                                  );
                                  const canExpand =
                                    detailSettings.length > 0 || plugin.settings.length === 0;
                                  const consent = consentCoverage[pluginConsentKey(plugin)];
                                  const loaded = effectiveLoaded(settings, plugin);
                                  const deploymentStatus = deploymentStatusLabel(plugin.deployment);
                                  const switchBusy = deploymentBusy.has(rowKey);

                                  return (
                                    <li key={rowKey} className="px-3 py-2.5">
                                      <div className="flex flex-wrap items-center gap-2 sm:gap-3">
                                        <button
                                          type="button"
                                          className="flex min-w-0 flex-1 items-center gap-2 rounded-md py-1 text-left hover:bg-ink/5 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
                                          aria-expanded={expanded}
                                          aria-controls={`plugin-settings-${rowKey}`}
                                          aria-describedby={
                                            plugin.description
                                              ? `plugin-description-${rowKey}`
                                              : undefined
                                          }
                                          disabled={!canExpand}
                                          onClick={() => {
                                            setExpandedPlugins((current) => {
                                              const next = new Set(current);
                                              if (next.has(rowKey)) next.delete(rowKey);
                                              else next.add(rowKey);
                                              return next;
                                            });
                                          }}
                                        >
                                          {canExpand ? (
                                            expanded ? (
                                              <ChevronDown className="h-4 w-4 shrink-0 text-ink/70" />
                                            ) : (
                                              <ChevronRight className="h-4 w-4 shrink-0 text-ink/70" />
                                            )
                                          ) : (
                                            <span className="inline-block h-4 w-4 shrink-0" />
                                          )}
                                          <PluginLogo plugin={plugin} />
                                          <span className="truncate font-medium text-ink">
                                            {plugin.display_name?.trim() || plugin.id}
                                          </span>
                                          {plugin.display_name?.trim() &&
                                          plugin.display_name.trim() !== plugin.id ? (
                                            <span className="hidden text-xs text-ink/70 sm:inline">
                                              {plugin.id}
                                            </span>
                                          ) : null}
                                          <span className="hidden text-xs text-ink/70 sm:inline">
                                            {plugin.family}
                                          </span>
                                          {instanceGroup && plugin.is_default === false ? (
                                            <span className="text-[10px] uppercase tracking-wide text-ink/70">
                                              instance
                                            </span>
                                          ) : null}
                                          {plugin.provenance ? (
                                            <span
                                              className="hidden max-w-[14rem] truncate font-mono text-[10px] text-ink/70 sm:inline"
                                              title={plugin.plugin_key ?? plugin.provenance}
                                            >
                                              {plugin.provenance}
                                            </span>
                                          ) : null}
                                        </button>

                                        {enabled !== null ? (
                                          <div className="ml-auto flex items-center gap-2">
                                            <Badge
                                              className={
                                                enabled
                                                  ? "bg-teal/15 text-ink normal-case tracking-normal"
                                                  : "bg-ink/5 text-ink/70 normal-case tracking-normal"
                                              }
                                            >
                                              {instanceGroup
                                                ? enabled
                                                  ? "Deployed"
                                                  : "Not deployed"
                                                : enabled
                                                  ? "Enabled"
                                                  : "Disabled"}
                                            </Badge>
                                            {deploymentStatus && deploymentStatus !== "Running" ? (
                                              <Badge
                                                className={
                                                  deploymentStatus === "Error"
                                                    ? "bg-brick/10 text-brick-text normal-case tracking-normal"
                                                    : "bg-ink/5 text-ink/70 normal-case tracking-normal"
                                                }
                                              >
                                                <span title={plugin.deployment?.detail}>
                                                  {deploymentStatus}
                                                </span>
                                              </Badge>
                                            ) : null}
                                            <PlacementBadge plugin={plugin} />
                                            <StorageSyncBadge plugin={plugin} />
                                            {loaded ? (
                                              <Badge className="bg-teal/10 text-ink/70 normal-case tracking-normal">
                                                Loaded
                                              </Badge>
                                            ) : null}
                                            {consent ? (
                                              <Badge
                                                className={
                                                  consent.covered
                                                    ? "bg-teal/15 text-ink normal-case tracking-normal"
                                                    : "bg-brick/10 text-brick-text normal-case tracking-normal"
                                                }
                                              >
                                                {consent.covered ? "Granted" : "Needs approval"}
                                              </Badge>
                                            ) : null}
                                            <input
                                              id={`plugin-enabled-${rowKey}`}
                                              type="checkbox"
                                              className="h-4 w-4 accent-teal"
                                              aria-label={`${plugin.display_name?.trim() || plugin.id} ${instanceGroup ? "deployed" : "enabled"}`}
                                              title={
                                                plugin.placement
                                                  ? "Placed by the library scheduler; change its placement instead"
                                                  : undefined
                                              }
                                              checked={enabled}
                                              disabled={
                                                switchBusy ||
                                                Boolean(plugin.placement) ||
                                                family === "database"
                                              }
                                              onChange={(e) =>
                                                void onPluginEnabledChange(
                                                  plugin,
                                                  enabledOption,
                                                  e.target.checked,
                                                )
                                              }
                                              onClick={(e) => e.stopPropagation()}
                                            />
                                          </div>
                                        ) : (
                                          <div className="ml-auto flex items-center gap-2">
                                            {loaded ? (
                                              <Badge className="bg-teal/10 text-ink/70 normal-case tracking-normal">
                                                Loaded
                                              </Badge>
                                            ) : null}
                                            {consent ? (
                                              <Badge
                                                className={
                                                  consent.covered
                                                    ? "bg-teal/15 text-ink normal-case tracking-normal"
                                                    : "bg-brick/10 text-brick-text normal-case tracking-normal"
                                                }
                                              >
                                                {consent.covered ? "Granted" : "Needs approval"}
                                              </Badge>
                                            ) : null}
                                            <span className="text-xs text-ink/70">
                                              {plugin.family}
                                            </span>
                                          </div>
                                        )}
                                      </div>

                                      {plugin.description ? (
                                        <p
                                          id={`plugin-description-${rowKey}`}
                                          className="pl-6 text-xs text-ink/70"
                                        >
                                          {plugin.description}
                                        </p>
                                      ) : null}

                                      {expanded ? (
                                        <div
                                          id={`plugin-settings-${rowKey}`}
                                          className="mt-3 border-t border-ink/10 pt-3"
                                        >
                                          {detailSettings.length === 0 ? (
                                            <p className="text-xs text-ink/70">
                                              {plugin.settings.length === 0
                                                ? "No editable settings exposed for this plugin."
                                                : "No additional settings beyond Enabled."}
                                            </p>
                                          ) : (
                                            <fieldset
                                              disabled={family === "database" && enabled === true}
                                              className="grid gap-3 sm:grid-cols-2"
                                            >
                                              {detailSettings.map((option) => {
                                                const control = renderPluginOption(plugin, option);
                                                if (option.value_type === "boolean") {
                                                  return (
                                                    <div
                                                      key={`${plugin.family}-${plugin.plugin_instance_id ?? plugin.id}-${option.key}`}
                                                      className="border-t border-ink/10 sm:col-span-2"
                                                    >
                                                      {control}
                                                    </div>
                                                  );
                                                }
                                                return control;
                                              })}
                                            </fieldset>
                                          )}
                                          {instanceGroup ? (
                                            <GuidedSetupPanel
                                              plugin={plugin}
                                              onChanged={reloadSettings}
                                              onSessionExpired={onSessionExpired}
                                            />
                                          ) : null}
                                          {instanceGroup ? (
                                            <DeliverabilityPanel
                                              plugin={plugin}
                                              onSessionExpired={onSessionExpired}
                                            />
                                          ) : null}
                                          {instanceGroup ? (
                                            <PlacementPanel
                                              plugin={plugin}
                                              onChanged={reloadSettings}
                                              onError={setError}
                                              onSessionExpired={onSessionExpired}
                                            />
                                          ) : null}
                                        </div>
                                      ) : null}
                                    </li>
                                  );
                                })}
                              </ul>
                            </div>
                          ))
                        )}
                      </section>
                    ) : null}
                  </form>
                ) : (
                  <ErrorStatePage
                    title="Operator settings unavailable"
                    message={
                      operatorLoadError ??
                      "Operator settings could not be loaded. Check your operator session, verify bookclerkd is running, then try Refresh."
                    }
                    onRetry={() => void refresh()}
                  />
                )
              ) : null}
            </div>
          </main>
        </div>
      </div>

      {onServerPage && settings && !loading ? (
        <div className="shrink-0 border-t border-ink/10 bg-paper/90 px-4 py-3 backdrop-blur-md">
          <div className={cn("flex flex-wrap items-center justify-between gap-3", pageWidthClass)}>
            <p
              className={`text-xs ${operatorHasValidationErrors ? "text-brick-text" : "text-ink/70"}`}
            >
              {errorElsewhere ? (
                <>
                  A value on{" "}
                  <a
                    href={pathForSettings({ page: errorElsewhere })}
                    onClick={inAppClick(() => openPage(errorElsewhere))}
                    className="font-semibold underline"
                  >
                    {settingsPageInfo(errorElsewhere).label}
                  </a>{" "}
                  needs correcting before you can save.
                </>
              ) : operatorHasValidationErrors ? (
                "Correct the marked values before saving."
              ) : operatorDirty ? (
                "You have unsaved changes."
              ) : (
                "No unsaved changes."
              )}
            </p>
            <Button
              type="submit"
              form="operator-settings-form"
              disabled={saving || !operatorDirty || operatorHasValidationErrors}
            >
              {saving ? "Saving…" : "Save settings"}
            </Button>
          </div>
        </div>
      ) : null}

      {consentPrompt ? (
        <PluginConsentDialog
          consent={consentPrompt}
          busy={consentBusy}
          error={consentError}
          onCancel={() => {
            setConsentPrompt(null);
            setConsentError(null);
            setPendingEnable(null);
          }}
          onApprove={(grant) => void onConsentApprove(grant)}
        />
      ) : null}
    </div>
  );
}
