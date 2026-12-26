import { useId, useMemo, useState, type CSSProperties, type ReactNode } from "react";
import { Bell, Check, ChevronDown, Globe, HardDrive, Layers, Shield, X } from "lucide-react";
import { ConsentScopes } from "@/components/ConsentScopes";
import { CpuCoresSlider } from "@/components/CpuCoresSlider";
import { LogoTile } from "@/components/LogoTile";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type {
  BucketDestinationOption,
  BucketTarget,
  PluginConsentResponse,
  PluginSettingDestination,
  PluginSettingDestinationApproval,
} from "@/lib/api";
import { consentScopesSummary, missingRequired, seedScopes } from "@/lib/consentScopes";
import {
  BUCKET_TOKEN_PREFIX,
  HOST_FILE_TOKEN_PREFIX,
  bindingLabel,
  hostValueReasons,
} from "@/lib/hostGrants";
import { hostPathPicker, pickHostPath, type HostPathKind } from "@/lib/hostPathPicker";
import { domainLabel, fetchHostsSummary } from "@/lib/networkGrant";
import { cn } from "@/lib/utils";

export type PluginConsentGrantDraft = {
  networkMode: string;
  domains: string[];
  tcp?: { host: string; ports: number[] }[];
  addressCidrs?: string[];
  allowUndeclaredPublicRedirects?: boolean;
  ownUserAgentHosts?: string[];
  bindings: string[];
  /** Where the operator points requested host files instead, by manifest path. */
  hostFileTargets?: Record<string, string>;
  /** The storage destination and prefix each approved bucket binding maps to. */
  bucketTargets?: Record<string, BucketTarget>;
  compatibilityFlags: string[];
  cpuMs?: number;
  subrequests?: number;
  diskMib?: number;
  memoryMib?: number;
  cpuCores?: number;
  extraProcesses?: number;
  /** Setting destinations the operator approves; the rest stay pending. */
  settingDestinations?: PluginSettingDestinationApproval[];
  /** Consent scopes the operator approves; the rest are refused. */
  scopes: string[];
  /** True when `scopes` leaves out one the plugin needs, which turns it off. */
  turnOff: boolean;
};

type SectionId = "scopes" | "network" | "bindings" | "resources" | "workerd" | "flags";

function formatTcp(grant: { host: string; ports: number[] }): string {
  return `${grant.host}:${grant.ports.join(",")}`;
}

function parseTcp(raw: string): { host: string; ports: number[] } | null {
  const value = raw.trim();
  const idx = value.lastIndexOf(":");
  if (idx <= 0) return null;
  const host = value.slice(0, idx).trim();
  const ports = value
    .slice(idx + 1)
    .split(",")
    .map((p) => Number.parseInt(p.trim(), 10))
    .filter((p) => Number.isInteger(p) && p >= 1 && p <= 65535);
  if (!host || ports.length === 0) return null;
  return { host, ports };
}

function uniqueValues(values: string[] | undefined): string[] {
  const out: string[] = [];
  for (const raw of values ?? []) {
    const value = raw.trim();
    if (!value) continue;
    if (!out.some((existing) => existing.toLowerCase() === value.toLowerCase())) {
      out.push(value);
    }
  }
  return out;
}

function parsePositiveInt(value: string, max?: number): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(parsed) || parsed < 1) return undefined;
  return max == null ? parsed : Math.min(parsed, max);
}

function parseNonNegInt(value: string, max?: number): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(parsed) || parsed < 0) return undefined;
  return max == null ? parsed : Math.min(parsed, max);
}

/**
 * The consent form's User-Agent block: the agent the host sends, and one
 * checkbox per host where the plugin asks to send its own agent instead.
 *
 * @param props.hostAgent - The host's agent, when the server reported it.
 * @param props.requested - Hosts the plugin asks to keep its own agent for.
 * @param props.reason - The plugin's reason, from `plugin.toml`.
 * @param props.selected - Hosts currently approved in the draft.
 * @param props.disabled - True while a request is in flight.
 * @param props.onChange - Receives the new approved host list.
 */
function UserAgentGrant({
  hostAgent,
  requested,
  reason,
  selected,
  disabled,
  onChange,
}: {
  hostAgent?: string;
  requested: string[];
  reason?: string;
  selected: string[];
  disabled: boolean;
  onChange: (hosts: string[]) => void;
}) {
  const agent = hostAgent ? <code className="font-mono">{hostAgent}</code> : "Bookclerk's agent";
  return (
    <div className="space-y-2 text-sm text-ink">
      <p className="font-medium">User-Agent</p>
      <p className="text-xs text-ink/70">Requests identify as {agent}.</p>
      {requested.length > 0 ? (
        <>
          <p className="text-xs text-ink/70">
            The plugin asks to send its own User-Agent to these hosts instead
            {reason ? `: ${reason}` : "."} Clear a host to send Bookclerk&apos;s agent there.
          </p>
          <ul className="space-y-1">
            {requested.map((host) => (
              <li key={host}>
                <label className="flex items-center gap-2">
                  <input
                    type="checkbox"
                    className="h-4 w-4 accent-teal"
                    checked={selected.includes(host)}
                    disabled={disabled}
                    onChange={(e) =>
                      onChange(
                        e.target.checked
                          ? uniqueValues([...selected, host])
                          : selected.filter((item) => item !== host),
                      )
                    }
                  />
                  <span className="font-mono text-xs">{host}</span>
                </label>
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </div>
  );
}

/**
 * Adds `extra` TCP grants to `base`, folding ports into an entry for the same
 * host. The server compares whole grants, so a manifest's `db:[5432,6432]`
 * must go back as one grant, not as `db:[5432]` plus `db:[6432]`.
 */
function mergeTcpGrants(
  base: { host: string; ports: number[] }[],
  extra: { host: string; ports: number[] }[],
): { host: string; ports: number[] }[] {
  const merged = base.map((grant) => ({ host: grant.host, ports: [...grant.ports] }));
  for (const grant of extra) {
    const same = merged.find((item) => item.host.toLowerCase() === grant.host.toLowerCase());
    if (same) {
      same.ports = [...new Set([...same.ports, ...grant.ports])].sort((a, b) => a - b);
    } else {
      merged.push({ host: grant.host, ports: [...grant.ports] });
    }
  }
  return merged;
}

function initialList(requested: string[], existing?: string[]): string[] {
  if (existing && existing.length > 0) return uniqueValues(existing);
  if (existing) return [];
  return uniqueValues(requested);
}

function formatCores(value: number): string {
  return (Number.isFinite(value) ? value : 0).toFixed(2);
}

function joinList(values: string[], empty = "none"): string {
  if (values.length === 0) return empty;
  if (values.length === 1) return values[0]!;
  if (values.length === 2) return `${values[0]} and ${values[1]}`;
  return `${values.slice(0, -1).join(", ")}, and ${values[values.length - 1]}`;
}

function ConsentSection({
  id,
  title,
  summary,
  preview,
  icon,
  open,
  onToggle,
  children,
}: {
  id: string;
  title: string;
  summary: string;
  /** Extra detail shown under the summary while collapsed (e.g. domain list). */
  preview?: ReactNode;
  icon: ReactNode;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const panelId = `${id}-panel`;
  return (
    <div className="border-b border-ink/10 last:border-b-0">
      <button
        type="button"
        id={id}
        aria-expanded={open}
        aria-controls={panelId}
        className="flex w-full items-start gap-3 py-3.5 text-left transition-colors hover:bg-ink/[0.03] focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-teal"
        onClick={onToggle}
      >
        <ChevronDown
          className={cn(
            "mt-0.5 h-4 w-4 shrink-0 text-ink/70 transition-transform duration-200",
            open ? "rotate-0" : "-rotate-90",
          )}
          aria-hidden
        />
        <span
          className="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center text-teal-text"
          aria-hidden
        >
          {icon}
        </span>
        <span className="min-w-0 flex-1">
          <span className="block text-sm font-semibold text-ink">{title}</span>
          <span className="mt-0.5 block text-sm leading-snug text-ink/70">{summary}</span>
          {!open && preview ? <div className="mt-2">{preview}</div> : null}
        </span>
      </button>
      <div
        id={panelId}
        role="region"
        aria-labelledby={id}
        className={cn(
          "grid transition-[grid-template-rows,opacity] duration-200 ease-out",
          open ? "grid-rows-[1fr] opacity-100" : "grid-rows-[0fr] opacity-0",
        )}
      >
        <div className="overflow-hidden">
          <div className="space-y-3 pb-4 pl-12 pr-1">{children}</div>
        </div>
      </div>
    </div>
  );
}

/** The key a setting destination is ticked under in the form. */
function settingDestinationKey(row: { setting: string; destination?: string }): string {
  return `${row.setting}\u0000${row.destination ?? ""}`;
}

/**
 * What kind of address a setting destination is, in operator words.
 *
 * @param row - One consent row with a destination.
 * @returns A short label, or null for a public name with nothing to add.
 */
function settingScopeLabel(row: PluginSettingDestination): string | null {
  switch (row.scope) {
    case "name":
      return "May be on your local network: this name may resolve to a private address, for this name only";
    case "localAddress":
      return "Local network: this one address";
    case "publicAddress":
      return "Public address";
    case "restricted":
      return "Loopback or special address: also needs an address-space CIDR below";
    default:
      return null;
  }
}

/**
 * The consent form's "From settings" block: one checkbox per destination a
 * network setting names, labelled with the setting it comes from.
 *
 * @param props.rows - The consent response's setting destinations.
 * @param props.selected - Keys (see `settingDestinationKey`) ticked in the draft.
 * @param props.disabled - True while a request is in flight or the network is denied.
 * @param props.onToggle - Receives the key of the row that was clicked.
 */
function SettingDestinationsGrant({
  rows,
  selected,
  disabled,
  onToggle,
}: {
  rows: PluginSettingDestination[];
  selected: Set<string>;
  disabled: boolean;
  onToggle: (key: string) => void;
}) {
  if (rows.length === 0) return null;
  return (
    <div className="space-y-2 border-b border-ink/10 py-3.5 pl-8 text-sm text-ink">
      <p className="font-medium">Destinations from settings</p>
      <p className="text-xs text-ink/70">
        These come from the plugin&apos;s settings. Changing a setting replaces its destination, and
        the new one waits for your approval.
      </p>
      <ul className="space-y-2">
        {rows.map((row) => {
          const key = settingDestinationKey(row);
          const rowKey = `${row.instanceId ?? "default"}:${row.setting}`;
          if (!row.destination) {
            return (
              <li key={rowKey} className="text-xs text-ink/70">
                <span className="font-medium text-ink/70">{row.label}</span>:{" "}
                {row.state === "invalid" ? (row.error ?? "invalid value") : "not set"}
              </li>
            );
          }
          const scope = settingScopeLabel(row);
          return (
            <li key={rowKey}>
              <label className="flex items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-0.5 h-4 w-4 accent-teal"
                  checked={selected.has(key)}
                  disabled={disabled}
                  onChange={() => onToggle(key)}
                />
                <span className="min-w-0">
                  <span className="font-mono text-[13px]">{row.destination}</span>{" "}
                  <span className="text-xs text-ink/70">
                    {row.network === "fetch" ? "HTTP" : "TCP"} · from {row.label}
                    {row.state === "pending" ? " · new" : ""}
                  </span>
                  {scope ? <span className="block text-xs text-ink/70">{scope}</span> : null}
                  {row.tls === false && row.scope !== "localAddress" ? (
                    <span className="block text-xs text-ink/70">
                      Not encrypted: the plugin trusts your network&apos;s DNS answer for this name.
                    </span>
                  ) : null}
                </span>
              </label>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/**
 * Where one requested host file is read from: the manifest path unless the
 * operator points it elsewhere. The plugin never sees the target.
 *
 * @param props.path - The path the manifest asks for.
 * @param props.value - The operator's target, or empty for the manifest path.
 * @param props.disabled - Whether the form is busy.
 * @param props.onChange - Takes a new target (empty to read the manifest path).
 * @param props.onPick - Opens the system's picker, in the desktop window only.
 */
function HostFileTarget({
  path,
  value,
  disabled,
  onChange,
  onPick,
}: {
  path: string;
  value: string;
  disabled: boolean;
  onChange: (target: string) => void;
  onPick?: (kind: HostPathKind) => void | Promise<void>;
}) {
  return (
    <div className="ml-6 mt-1.5 space-y-1">
      <label className="block text-xs text-ink/70">
        Read from (the plugin still sees {path})
        <Input
          className="mt-1 font-mono text-xs"
          value={value}
          placeholder={path}
          disabled={disabled}
          spellCheck={false}
          onChange={(e) => onChange(e.target.value)}
        />
      </label>
      {onPick ? (
        <div className="flex gap-2">
          <Button
            type="button"
            variant="ghost"
            className="px-2 py-1 text-xs"
            disabled={disabled}
            onClick={() => void onPick("file")}
          >
            Choose file…
          </Button>
          <Button
            type="button"
            variant="ghost"
            className="px-2 py-1 text-xs"
            disabled={disabled}
            onClick={() => void onPick("folder")}
          >
            Choose folder…
          </Button>
        </div>
      ) : null}
    </div>
  );
}

/**
 * Where one bucket binding points: a storage destination deployed on this
 * node and the folder (prefix) inside it the plugin is confined to.
 *
 * @param props.binding - The binding name from the manifest.
 * @param props.value - The current target; empty fields until chosen.
 * @param props.options - Storage destinations deployed on this node.
 * @param props.disabled - Whether the form is busy.
 * @param props.onChange - Takes the new target.
 */
function BucketTargetFields({
  binding,
  value,
  options,
  disabled,
  onChange,
}: {
  binding: string;
  value: BucketTarget;
  options: BucketDestinationOption[];
  disabled: boolean;
  onChange: (target: BucketTarget) => void;
}) {
  // A stored mapping whose destination is not deployed here stays visible
  // (and is kept unless the operator clears it), so a folder edit never
  // silently targets a destination the form does not show.
  const unavailable =
    value.destination !== "" && !options.some((option) => option.id === value.destination);
  return (
    <div className="ml-6 mt-1.5 space-y-1.5">
      {options.length === 0 && !unavailable ? (
        <p className="text-xs text-ink/70">
          No storage destination is deployed on this computer yet. Deploy one, then come back to
          choose where {binding} keeps its files.
        </p>
      ) : (
        <label className="block text-xs text-ink/70">
          Storage destination
          <select
            className="mt-1 block w-full rounded border border-ink/20 bg-transparent px-2 py-1 text-xs"
            value={value.destination}
            disabled={disabled}
            onChange={(e) => onChange({ ...value, destination: e.target.value })}
          >
            <option value="">{unavailable ? "Clear this mapping" : "Choose a destination…"}</option>
            {unavailable ? (
              <option value={value.destination}>
                Not deployed on this computer ({value.destination.slice(0, 8)}…)
              </option>
            ) : null}
            {options.map((option) => (
              <option key={option.id} value={option.id}>
                {option.label}
              </option>
            ))}
          </select>
          {unavailable ? (
            <span className="mt-1 block">
              The chosen destination is not deployed here, so {binding} answers “unavailable” until
              it is. Keep it to wait, or pick another.
            </span>
          ) : null}
        </label>
      )}
      <label className="block text-xs text-ink/70">
        Folder inside it (the plugin sees only this folder)
        <Input
          className="mt-1 font-mono text-xs"
          value={value.prefix}
          placeholder={`plugins/${binding.toLowerCase()}/`}
          disabled={disabled}
          spellCheck={false}
          onChange={(e) => onChange({ ...value, prefix: e.target.value })}
        />
      </label>
    </div>
  );
}

/**
 * Branded plugin consent dialog in an OAuth-style grant review layout.
 *
 * Default view lists clear permission summaries. Each section expands for
 * advanced operator configuration. Host hard caps still apply.
 *
 * @param props - Consent payload, busy state, why the last approval was
 * refused, close handler, and approve callback.
 */
export function PluginConsentDialog({
  consent,
  busy,
  error,
  onCancel,
  onApprove,
}: {
  consent: PluginConsentResponse;
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onApprove: (grant: PluginConsentGrantDraft) => void | Promise<void>;
}) {
  const request = consent.request;
  const existing = consent.existing;
  const pending = consent.pending;
  // The header line ("Awaiting consent …") is replaced by this dialog's own heading.
  const pendingLines = (pending?.lines ?? []).slice(1).map((line) => line.trim());
  const brand = consent.brand;
  const limits = consent.limits;
  const isWorkerd = consent.runtime === "workerd";
  const brandName = brand?.name?.trim() || request.pluginId || consent.plugin_id;
  // Opened again on a plugin already allowed: it says what holds now.
  const accepted =
    consent.covered && existing?.approvedAt
      ? new Date(existing.approvedAt).toLocaleDateString(undefined, { dateStyle: "long" })
      : null;
  const knownBindings = uniqueValues([
    ...(limits.known_bindings ?? []),
    ...request.bindings,
    // Not what the plugin no longer asks for: a binding it dropped or renamed is not offered.
    ...(existing?.bindings ?? []).filter((binding) => request.bindings.includes(binding)),
  ]);
  const titleId = useId();
  /** Exclusive accordion — one advanced section at a time, OAuth-style. */
  const [openSection, setOpenSection] = useState<SectionId | null>(null);
  const [networkMode, setNetworkMode] = useState(request.networkMode || "deny");
  const [domains, setDomains] = useState<string[]>([]);
  const [domainDraft, setDomainDraft] = useState("");
  const [tcp, setTcp] = useState<{ host: string; ports: number[] }[]>([]);
  const [tcpDraft, setTcpDraft] = useState("");
  const [addressCidrs, setAddressCidrs] = useState<string[]>([]);
  const [cidrDraft, setCidrDraft] = useState("");
  const [allowUndeclaredPublicRedirects, setAllowUndeclaredPublicRedirects] = useState(false);
  const [ownUserAgentHosts, setOwnUserAgentHosts] = useState<string[]>([]);
  const [bindings, setBindings] = useState<string[]>([]);
  const [hostFileTargets, setHostFileTargets] = useState<Record<string, string>>({});
  const [bucketTargets, setBucketTargets] = useState<Record<string, BucketTarget>>({});
  const bucketOptions = useMemo(() => consent.bucket_destinations ?? [], [consent]);
  const picker = useMemo(() => hostPathPicker(), []);
  const [compatibilityFlags, setCompatibilityFlags] = useState<string[]>([]);
  const [flagDraft, setFlagDraft] = useState("");
  const [cpuMs, setCpuMs] = useState("");
  const [subrequests, setSubrequests] = useState("");
  const [diskMib, setDiskMib] = useState("");
  const [memoryMib, setMemoryMib] = useState("");
  const [cpuCores, setCpuCores] = useState(limits.cpu_cores ?? 0.8);
  const [extraProcesses, setExtraProcesses] = useState(String(limits.extra_processes ?? 2));
  const settingRows = useMemo(() => consent.setting_destinations ?? [], [consent]);
  const [settingSelection, setSettingSelection] = useState<Set<string>>(new Set());
  const scopeRows = useMemo(() => consent.scopes ?? [], [consent]);
  const [scopes, setScopes] = useState<string[]>([]);
  const turnsOff = missingRequired(scopeRows, scopes).length > 0;

  // Each consent (a first install, or a new version's request) seeds the
  // form while rendering, before it is first painted.
  const [seededFor, setSeededFor] = useState<typeof consent | null>(null);
  if (seededFor !== consent) {
    setSeededFor(consent);
    setNetworkMode(existing?.networkMode || request.networkMode || "deny");
    // What a new version adds is shown ticked, as a first install shows the whole request:
    // accepting approves it, unticking denies it. It is listed under "New in this version".
    setDomains(
      uniqueValues([
        ...initialList(request.domains, existing?.domains),
        ...(pending?.domains ?? []),
      ]),
    );
    setTcp(
      mergeTcpGrants(
        (existing?.tcp && existing.tcp.length > 0 ? existing.tcp : request.tcp) ?? [],
        pending?.tcp ?? [],
      ),
    );
    setAddressCidrs(
      uniqueValues([
        ...initialList(request.addressCidrs ?? [], existing?.addressCidrs),
        ...(pending?.addressCidrs ?? []),
      ]),
    );
    setAllowUndeclaredPublicRedirects(
      Boolean(pending?.allowUndeclaredPublicRedirects) ||
        (existing?.allowUndeclaredPublicRedirects ??
          request.allowUndeclaredPublicRedirects ??
          false),
    );
    setOwnUserAgentHosts(
      initialList(request.ownUserAgentHosts ?? [], existing?.ownUserAgentHosts).filter((host) =>
        (request.ownUserAgentHosts ?? []).includes(host),
      ),
    );
    // A binding the plugin no longer asks for would make the approval fail. One it adds is not
    // ticked: nothing records a refused binding, so it may be one the operator turned off.
    setBindings(
      initialList(request.bindings, existing?.bindings).filter((binding) =>
        request.bindings.includes(binding),
      ),
    );
    setHostFileTargets({ ...(existing?.hostFileTargets ?? {}) });
    setBucketTargets({ ...(existing?.bucketTargets ?? {}) });
    setCompatibilityFlags(initialList(request.compatibilityFlags, existing?.compatibilityFlags));
    setCpuMs(String(existing?.cpuMs ?? request.cpuMs ?? limits.cpu_ms ?? ""));
    setSubrequests(
      String(existing?.subrequests ?? request.subrequests ?? limits.subrequests ?? ""),
    );
    setDiskMib(String(existing?.diskMib ?? request.diskMib ?? limits.disk_mib ?? ""));
    setMemoryMib(String(existing?.memoryMib ?? request.memoryMib ?? limits.memory_mib ?? ""));
    setCpuCores(existing?.cpuCores ?? request.cpuCores ?? limits.cpu_cores ?? 0.8);
    setExtraProcesses(
      String(existing?.extraProcesses ?? request.extraProcesses ?? limits.extra_processes ?? 2),
    );
    // A destination a setting names now is shown ticked, like what a new version adds.
    setSettingSelection(
      new Set(
        settingRows
          .filter((row) => row.destination && (row.state === "approved" || row.state === "pending"))
          .map(settingDestinationKey),
      ),
    );
    setDomainDraft("");
    setTcpDraft("");
    setCidrDraft("");
    setFlagDraft("");
    setScopes(seedScopes(scopeRows, existing));
    // What a plugin learns about people is never left behind a closed section.
    setOpenSection(scopeRows.length > 0 ? "scopes" : null);
  }

  const selectedDomains = useMemo(() => uniqueValues(domains), [domains]);
  const suggestedDomains = useMemo(
    () => uniqueValues([...request.domains, ...selectedDomains]),
    [request.domains, selectedDomains],
  );

  const networkSummary = useMemo(() => {
    if (networkMode === "deny") return "No network access";
    const parts: string[] = [];
    if (isWorkerd) {
      parts.push(fetchHostsSummary(selectedDomains));
    }
    if (tcp.length > 0) {
      parts.push(`${tcp.length} TCP grant${tcp.length === 1 ? "" : "s"}`);
    }
    if (addressCidrs.length > 0) {
      parts.push(`${addressCidrs.length} CIDR${addressCidrs.length === 1 ? "" : "s"}`);
    }
    const fromSettings = settingRows.filter((row) =>
      settingSelection.has(settingDestinationKey(row)),
    ).length;
    if (fromSettings > 0) {
      parts.push(`${fromSettings} destination${fromSettings === 1 ? "" : "s"} from settings`);
    }
    if (allowUndeclaredPublicRedirects) {
      parts.push("undeclared public redirects");
    }
    if (ownUserAgentHosts.length > 0) {
      parts.push(
        `own User-Agent for ${ownUserAgentHosts.length} host${ownUserAgentHosts.length === 1 ? "" : "s"}`,
      );
    }
    if (parts.length === 0) {
      return isWorkerd
        ? "Outbound network with no destinations selected"
        : "Outbound network (mediated TCP; no ambient Internet)";
    }
    return `Outbound network: ${parts.join(", ")}`;
  }, [
    allowUndeclaredPublicRedirects,
    addressCidrs.length,
    isWorkerd,
    networkMode,
    ownUserAgentHosts.length,
    selectedDomains,
    settingRows,
    settingSelection,
    tcp.length,
  ]);

  const networkDomainPreview =
    isWorkerd && networkMode !== "deny" && selectedDomains.length > 0 ? (
      <ul className="space-y-1 text-sm text-ink/70">
        {selectedDomains.map((domain) => (
          <li key={domain} className="font-mono text-[13px] leading-snug">
            {domainLabel(domain)}
          </li>
        ))}
      </ul>
    ) : null;

  const bindingsSummary = useMemo(() => {
    if (bindings.length === 0) return "No host bindings";
    return `Access ${joinList(bindings)}`;
  }, [bindings]);

  const resourcesSummary = useMemo(() => {
    const memory = parsePositiveInt(memoryMib, limits.max_memory_mib) ?? limits.memory_mib;
    const disk = parsePositiveInt(diskMib, limits.max_disk_mib) ?? limits.disk_mib;
    const parts = [`${memory} MiB memory`, `${disk} MiB disk`];
    if (!isWorkerd) {
      const extra =
        parseNonNegInt(extraProcesses, limits.max_extra_processes) ?? limits.extra_processes;
      parts.splice(
        1,
        0,
        `${formatCores(cpuCores)} CPU cores`,
        `${extra} additional processes/threads`,
      );
    }
    return `Use up to ${joinList(parts)}`;
  }, [
    cpuCores,
    diskMib,
    extraProcesses,
    isWorkerd,
    limits.disk_mib,
    limits.extra_processes,
    limits.max_disk_mib,
    limits.max_extra_processes,
    limits.memory_mib,
    limits.max_memory_mib,
    memoryMib,
  ]);

  const workerdSummary = useMemo(() => {
    const cpu = parsePositiveInt(cpuMs, limits.max_cpu_ms) ?? limits.cpu_ms;
    const subs = parsePositiveInt(subrequests, limits.max_subrequests) ?? limits.subrequests;
    return `Isolate budget of ${cpu.toLocaleString()} ms CPU and ${subs.toLocaleString()} subrequests`;
  }, [
    cpuMs,
    limits.cpu_ms,
    limits.max_cpu_ms,
    limits.max_subrequests,
    limits.subrequests,
    subrequests,
  ]);

  const flagsSummary = useMemo(() => {
    if (compatibilityFlags.length === 0) return "No compatibility flags";
    if (compatibilityFlags.length <= 2) return joinList(compatibilityFlags);
    return `${compatibilityFlags.length} compatibility flags`;
  }, [compatibilityFlags]);

  function toggleSection(id: SectionId) {
    setOpenSection((current) => (current === id ? null : id));
  }

  function toggleValue(
    value: string,
    checked: boolean,
    setter: (next: string[]) => void,
    current: string[],
  ) {
    setter(
      checked
        ? uniqueValues([...current, value])
        : current.filter((item) => item.toLowerCase() !== value.toLowerCase()),
    );
  }

  function addDomain() {
    const value = domainDraft.trim();
    if (!value) return;
    setDomains((current) => uniqueValues([...current, value]));
    setDomainDraft("");
  }

  function addTcp() {
    const parsed = parseTcp(tcpDraft);
    if (!parsed) return;
    setTcp((current) => {
      if (current.some((item) => formatTcp(item) === formatTcp(parsed))) {
        return current;
      }
      return [...current, parsed];
    });
    setTcpDraft("");
  }

  function addCidr() {
    const value = cidrDraft.trim();
    if (!value) return;
    setAddressCidrs((current) => uniqueValues([...current, value]));
    setCidrDraft("");
  }

  function addFlag() {
    const value = flagDraft.trim();
    if (!value) return;
    setCompatibilityFlags((current) => uniqueValues([...current, value]));
    setFlagDraft("");
  }

  const accentStyle: CSSProperties = {
    background: brand?.accent || brand?.bg || undefined,
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-scrim px-4 py-8 sm:py-10 short:py-3"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className="consent-dialog-enter w-full sm:my-auto max-w-md overflow-hidden rounded-xl border border-ink/10 bg-paper shadow-xl outline-none"
      >
        <div className="h-1 bg-teal" style={accentStyle} />

        <div className="relative px-6 pt-5 pb-2">
          <Button
            type="button"
            variant="ghost"
            className="absolute right-3 top-3 h-8 w-8 shrink-0 px-0"
            disabled={busy}
            onClick={onCancel}
            aria-label="Close plugin consent"
          >
            <X className="h-4 w-4" />
          </Button>

          <div className="flex items-center gap-3 pr-8">
            <LogoTile
              sources={[brand?.logo]}
              name={brandName}
              brand={{
                bg: brand?.bg || "var(--color-ink)",
                fg: brand?.fg || "var(--color-paper)",
              }}
              className="h-12 w-12"
            />
            <div className="min-w-0">
              <p className="truncate text-base font-semibold text-ink">{brandName}</p>
              <p className="truncate text-xs text-ink/70">
                {[
                  request.entrypoints?.length ? request.entrypoints.join(" · ") : "plugin",
                  isWorkerd ? "workerd" : "native",
                  consent.provenance,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
              {consent.plugin_key ? (
                <p
                  className="mt-1 truncate font-mono text-[10px] text-ink/70"
                  title={consent.plugin_key}
                >
                  {consent.plugin_key}
                </p>
              ) : null}
            </div>
          </div>

          <h2
            id={titleId}
            className="mt-5 font-display text-2xl font-semibold tracking-tight text-ink"
          >
            {accepted ? `What ${brandName} may do` : "Permissions requested"}
          </h2>
          <p className="mt-1.5 text-sm text-ink/70">
            {accepted
              ? `Accepted on ${accepted}. A change applies once you save it.`
              : existing
                ? "It asks for more than you accepted before. Open a section to change it."
                : "Review what it asks for, then accept to turn it on. Open a section to change it."}
          </p>
        </div>

        <div className="max-h-[min(58vh,28rem)] overflow-y-auto px-6">
          {pendingLines.length > 0 ? (
            <div
              role="note"
              className="mt-3 rounded-md border border-brick/30 bg-brick/5 px-3 py-2 text-xs text-ink/75"
            >
              <p className="font-semibold text-ink">New in this version</p>
              <p className="mt-0.5">
                The plugin keeps running under your earlier grant until you accept these. Untick any
                you don&apos;t want.
              </p>
              <ul className="mt-1 list-disc space-y-0.5 pl-4">
                {pendingLines.map((line) => (
                  <li key={line} className="break-words">
                    {line}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          <p className="pb-1 pt-3 text-[11px] font-semibold uppercase tracking-[0.08em] text-ink/70">
            {accepted ? "This plugin may" : "This plugin would like to"}
          </p>

          {scopeRows.length > 0 ? (
            <ConsentSection
              id="consent-scopes"
              title="What it learns and sends"
              summary={consentScopesSummary(scopeRows, scopes)}
              icon={<Bell className="h-4 w-4" />}
              open={openSection === "scopes"}
              onToggle={() => toggleSection("scopes")}
            >
              <ConsentScopes
                pluginName={brandName}
                scopes={scopeRows}
                selected={scopes}
                earlier={existing}
                disabled={busy}
                onChange={setScopes}
              />
            </ConsentSection>
          ) : null}

          <ConsentSection
            id="consent-network"
            title="Network access"
            summary={networkSummary}
            preview={networkDomainPreview}
            icon={
              networkMode === "deny" ? (
                <Shield className="h-4 w-4" />
              ) : (
                <Globe className="h-4 w-4" />
              )
            }
            open={openSection === "network"}
            onToggle={() => toggleSection("network")}
          >
            <p className="text-xs text-ink/70">
              {isWorkerd
                ? "The plugin's sandbox has no network of its own: every connection goes through Bookclerk, which checks it against this grant. Fetch hosts are the isolate allowlist, and you may add destinations the author omitted. TCP connect() is a separate grant. Undeclared public redirects never include loopback, private networks, or cloud metadata. A fetch host without a port reaches ports 80 and 443 only; add host:port for another."
                : "Native guests cannot declare fetch domains. The guest's sandbox has no network of its own: outbound TCP goes through Bookclerk's socket proxy, with the same policy as workerd connect()."}
            </p>
            <select
              className="w-full rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30"
              aria-label="Network access"
              value={networkMode}
              disabled={busy}
              onChange={(e) => setNetworkMode(e.target.value)}
            >
              <option value="outbound">Allow outbound network</option>
              <option value="deny">Deny network</option>
            </select>
            {isWorkerd ? (
              <div className="space-y-2">
                <p className="text-xs font-medium text-ink/70">Allowed domains</p>
                <div className="flex flex-wrap gap-1.5">
                  {suggestedDomains.map((domain) => {
                    const checked = selectedDomains.some(
                      (item) => item.toLowerCase() === domain.toLowerCase(),
                    );
                    const extra = !request.domains.some(
                      (item) => item.toLowerCase() === domain.toLowerCase(),
                    );
                    return (
                      <button
                        key={domain}
                        type="button"
                        disabled={busy || networkMode === "deny"}
                        className={cn(
                          "rounded-md border px-2 py-1 text-xs font-medium transition-colors",
                          checked
                            ? "border-teal/40 bg-teal/15 text-ink"
                            : "border-ink/10 bg-paper/80 text-ink/70",
                        )}
                        onClick={() =>
                          setDomains((current) =>
                            checked
                              ? current.filter(
                                  (item) => item.toLowerCase() !== domain.toLowerCase(),
                                )
                              : uniqueValues([...current, domain]),
                          )
                        }
                      >
                        {domainLabel(domain)}
                        {extra ? " +" : ""}
                      </button>
                    );
                  })}
                </div>
                <div className="flex gap-2">
                  <Input
                    value={domainDraft}
                    disabled={busy || networkMode === "deny"}
                    onChange={(e) => setDomainDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addDomain();
                      }
                    }}
                    placeholder="Add domain"
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <Button
                    type="button"
                    variant="secondary"
                    disabled={busy || networkMode === "deny" || !domainDraft.trim()}
                    onClick={addDomain}
                  >
                    Add
                  </Button>
                </div>
              </div>
            ) : null}
            {networkMode !== "deny" ? (
              <div className="space-y-3">
                <div className="space-y-2">
                  <p className="text-xs font-medium text-ink/70">TCP connect (host:ports)</p>
                  <div className="flex flex-wrap gap-1.5">
                    {tcp.map((grant) => (
                      <button
                        key={formatTcp(grant)}
                        type="button"
                        disabled={busy}
                        className="rounded-md border border-teal/40 bg-teal/15 px-2 py-1 text-xs font-medium text-ink"
                        onClick={() =>
                          setTcp((current) =>
                            current.filter((item) => formatTcp(item) !== formatTcp(grant)),
                          )
                        }
                      >
                        {formatTcp(grant)}
                      </button>
                    ))}
                  </div>
                  <div className="flex gap-2">
                    <Input
                      value={tcpDraft}
                      disabled={busy}
                      onChange={(e) => setTcpDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          addTcp();
                        }
                      }}
                      placeholder="db.example.com:5432"
                      autoComplete="off"
                      spellCheck={false}
                    />
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={busy || !tcpDraft.trim()}
                      onClick={addTcp}
                    >
                      Add
                    </Button>
                  </div>
                </div>
                <div className="space-y-2">
                  <p className="text-xs font-medium text-ink/70">Address-space CIDRs</p>
                  <p className="text-xs text-ink/70">
                    Default is public Internet only. Grant loopback, RFC1918, or link-local
                    explicitly (`127.0.0.1/32`, `10.0.0.0/8`).
                  </p>
                  <div className="flex flex-wrap gap-1.5">
                    {addressCidrs.map((cidr) => (
                      <button
                        key={cidr}
                        type="button"
                        disabled={busy}
                        className="rounded-md border border-teal/40 bg-teal/15 px-2 py-1 font-mono text-xs text-ink"
                        onClick={() =>
                          setAddressCidrs((current) => current.filter((item) => item !== cidr))
                        }
                      >
                        {cidr}
                      </button>
                    ))}
                  </div>
                  <div className="flex gap-2">
                    <Input
                      value={cidrDraft}
                      disabled={busy}
                      onChange={(e) => setCidrDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          addCidr();
                        }
                      }}
                      placeholder="10.0.60.100/32"
                      autoComplete="off"
                      spellCheck={false}
                    />
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={busy || !cidrDraft.trim()}
                      onClick={addCidr}
                    >
                      Add
                    </Button>
                  </div>
                </div>
                {isWorkerd ? (
                  <label className="flex items-start gap-2 text-sm text-ink">
                    <input
                      type="checkbox"
                      className="mt-0.5 h-4 w-4 accent-teal"
                      checked={allowUndeclaredPublicRedirects}
                      disabled={busy}
                      onChange={(e) => setAllowUndeclaredPublicRedirects(e.target.checked)}
                    />
                    <span>
                      Allow redirects to undeclared public destinations
                      <span className="mt-0.5 block text-xs text-ink/70">
                        Still cannot reach loopback, RFC1918, link-local, or metadata without a CIDR
                        grant.
                      </span>
                    </span>
                  </label>
                ) : null}
                <UserAgentGrant
                  hostAgent={consent.host_user_agent}
                  requested={request.ownUserAgentHosts ?? []}
                  reason={request.ownUserAgentReason}
                  selected={ownUserAgentHosts}
                  disabled={busy}
                  onChange={setOwnUserAgentHosts}
                />
              </div>
            ) : null}
          </ConsentSection>

          <SettingDestinationsGrant
            rows={settingRows}
            selected={settingSelection}
            disabled={busy || networkMode === "deny"}
            onToggle={(key) =>
              setSettingSelection((current) => {
                const next = new Set(current);
                if (next.has(key)) next.delete(key);
                else next.add(key);
                return next;
              })
            }
          />

          <ConsentSection
            id="consent-bindings"
            title="Host bindings"
            summary={bindingsSummary}
            icon={<Layers className="h-4 w-4" />}
            open={openSection === "bindings"}
            onToggle={() => toggleSection("bindings")}
          >
            <p className="text-xs text-ink/70">
              Shared by native and workerd guests. Grant or remove bindings relative to the plugin
              request.
            </p>
            <ul className="space-y-2">
              {knownBindings.map((binding) => {
                const requested = request.bindings.some(
                  (item) => item.toLowerCase() === binding.toLowerCase(),
                );
                const checked = bindings.some(
                  (item) => item.toLowerCase() === binding.toLowerCase(),
                );
                return (
                  <li key={binding}>
                    <label className="flex cursor-pointer items-center gap-2.5 text-sm text-ink">
                      <input
                        type="checkbox"
                        className="h-4 w-4 accent-teal"
                        checked={checked}
                        disabled={busy}
                        onChange={(e) =>
                          toggleValue(binding, e.target.checked, setBindings, bindings)
                        }
                      />
                      <span className="flex items-center gap-1.5">
                        {checked ? (
                          <Check className="h-3.5 w-3.5 text-teal-text" aria-hidden />
                        ) : null}
                        <BindingName
                          token={binding}
                          pluginId={request.pluginId}
                          metricsBlobs={request.metricsBlobs}
                        />
                        {!requested ? <span className="text-xs text-ink/70">extra</span> : null}
                      </span>
                    </label>
                    {checked && binding.startsWith(HOST_FILE_TOKEN_PREFIX) ? (
                      <HostFileTarget
                        path={binding.slice(HOST_FILE_TOKEN_PREFIX.length)}
                        value={hostFileTargets[binding.slice(HOST_FILE_TOKEN_PREFIX.length)] ?? ""}
                        disabled={busy}
                        onChange={(target) =>
                          setHostFileTargets((current) => ({
                            ...current,
                            [binding.slice(HOST_FILE_TOKEN_PREFIX.length)]: target,
                          }))
                        }
                        onPick={
                          picker
                            ? async (kind) => {
                                const picked = await pickHostPath(picker, kind);
                                if (picked !== null) {
                                  setHostFileTargets((current) => ({
                                    ...current,
                                    [binding.slice(HOST_FILE_TOKEN_PREFIX.length)]: picked,
                                  }));
                                }
                              }
                            : undefined
                        }
                      />
                    ) : null}
                    {checked && binding.startsWith(BUCKET_TOKEN_PREFIX) ? (
                      <BucketTargetFields
                        binding={binding.slice(BUCKET_TOKEN_PREFIX.length)}
                        value={
                          bucketTargets[binding.slice(BUCKET_TOKEN_PREFIX.length)] ?? {
                            destination: "",
                            prefix: "",
                          }
                        }
                        options={bucketOptions}
                        disabled={busy}
                        onChange={(target) =>
                          setBucketTargets((current) => ({
                            ...current,
                            [binding.slice(BUCKET_TOKEN_PREFIX.length)]: target,
                          }))
                        }
                      />
                    ) : null}
                  </li>
                );
              })}
            </ul>
            {hostValueReasons(request.bindings, request.hostEnvReason, request.hostFilesReason).map(
              (line) => (
                <p key={line} className="text-xs text-ink/70">
                  Plugin&apos;s reason. {line}
                </p>
              ),
            )}
          </ConsentSection>

          <ConsentSection
            id="consent-resources"
            title="Jail resources"
            summary={resourcesSummary}
            icon={<HardDrive className="h-4 w-4" />}
            open={openSection === "resources"}
            onToggle={() => toggleSection("resources")}
          >
            <p className="text-xs text-ink/70">
              {isWorkerd
                ? "Memory and disk apply via the OS jail. Process headroom is host-managed. Isolate CPU is configured separately."
                : "Applied via the OS jail. CPU is cores (1.00 = one logical CPU). Additional processes/threads are beyond the main guest (Linux counts threads). Disk budgets cover each of data/ and tmp/."}
            </p>
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="space-y-1.5 text-sm font-medium text-ink">
                Memory MiB
                <Input
                  type="number"
                  min={1}
                  max={limits.max_memory_mib}
                  value={memoryMib}
                  disabled={busy}
                  onChange={(e) => setMemoryMib(e.target.value)}
                />
                <span className="block text-xs font-normal text-ink/70">
                  Max {limits.max_memory_mib}
                </span>
              </label>
              {!isWorkerd ? (
                <label className="space-y-1.5 text-sm font-medium text-ink">
                  Additional processes / threads
                  <Input
                    type="number"
                    min={0}
                    max={limits.max_extra_processes}
                    value={extraProcesses}
                    disabled={busy}
                    onChange={(e) => setExtraProcesses(e.target.value)}
                  />
                  <span className="block text-xs font-normal text-ink/70">
                    Beyond the main guest process. Max {limits.max_extra_processes}
                  </span>
                </label>
              ) : null}
              <label className="space-y-1.5 text-sm font-medium text-ink sm:col-span-2">
                Disk MiB
                <Input
                  type="number"
                  min={1}
                  max={limits.max_disk_mib}
                  value={diskMib}
                  disabled={busy}
                  onChange={(e) => setDiskMib(e.target.value)}
                />
                <span className="block text-xs font-normal text-ink/70">
                  Max {limits.max_disk_mib} (each for data/ and tmp/)
                </span>
              </label>
              {!isWorkerd ? (
                <div className="sm:col-span-2">
                  <CpuCoresSlider
                    value={cpuCores}
                    onChange={setCpuCores}
                    hostMaxCores={limits.max_cpu_cores}
                    manifestCores={request.cpuCores ?? limits.cpu_cores}
                    globalCores={limits.jail_cpu_cores ?? null}
                    disabled={busy}
                  />
                </div>
              ) : null}
            </div>
          </ConsentSection>

          {isWorkerd ? (
            <ConsentSection
              id="consent-workerd"
              title="Isolate limits"
              summary={workerdSummary}
              icon={<Shield className="h-4 w-4" />}
              open={openSection === "workerd"}
              onToggle={() => toggleSection("workerd")}
            >
              <p className="text-xs text-ink/70">
                Workerd CPU soft budget and egress subrequest budget. Host maxes:{" "}
                {limits.max_cpu_ms.toLocaleString()} ms / {limits.max_subrequests.toLocaleString()}{" "}
                subrequests.
              </p>
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1.5 text-sm font-medium text-ink">
                  CPU milliseconds
                  <Input
                    type="number"
                    min={1}
                    max={limits.max_cpu_ms}
                    value={cpuMs}
                    disabled={busy}
                    onChange={(e) => setCpuMs(e.target.value)}
                  />
                </label>
                <label className="space-y-1.5 text-sm font-medium text-ink">
                  Subrequests
                  <Input
                    type="number"
                    min={1}
                    max={limits.max_subrequests}
                    value={subrequests}
                    disabled={busy}
                    onChange={(e) => setSubrequests(e.target.value)}
                  />
                </label>
              </div>
            </ConsentSection>
          ) : null}

          {isWorkerd ? (
            <ConsentSection
              id="consent-flags"
              title="Compatibility flags"
              summary={flagsSummary}
              icon={<Layers className="h-4 w-4" />}
              open={openSection === "flags"}
              onToggle={() => toggleSection("flags")}
            >
              <p className="text-xs text-ink/70">
                Workerd-only. Add or remove flags relative to the plugin request.
              </p>
              <ul className="space-y-2">
                {uniqueValues([...request.compatibilityFlags, ...compatibilityFlags]).map(
                  (flag) => (
                    <li key={flag}>
                      <label className="flex cursor-pointer items-center gap-2.5 text-sm text-ink">
                        <input
                          type="checkbox"
                          className="h-4 w-4 accent-teal"
                          checked={compatibilityFlags.some(
                            (item) => item.toLowerCase() === flag.toLowerCase(),
                          )}
                          disabled={busy}
                          onChange={(e) =>
                            toggleValue(
                              flag,
                              e.target.checked,
                              setCompatibilityFlags,
                              compatibilityFlags,
                            )
                          }
                        />
                        {flag}
                      </label>
                    </li>
                  ),
                )}
              </ul>
              <div className="flex gap-2">
                <Input
                  value={flagDraft}
                  disabled={busy}
                  onChange={(e) => setFlagDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      addFlag();
                    }
                  }}
                  placeholder="Add compatibility flag"
                  autoComplete="off"
                  spellCheck={false}
                />
                <Button
                  type="button"
                  variant="secondary"
                  disabled={busy || !flagDraft.trim()}
                  onClick={addFlag}
                >
                  Add
                </Button>
              </div>
            </ConsentSection>
          ) : null}

          <p className="border-t border-ink/10 py-4 text-xs leading-relaxed text-ink/70">
            {accepted
              ? "Taking away something the plugin needs may break it."
              : "Accepting lets this plugin run with what you allow here. Taking away something it needs may break it."}{" "}
            Bookclerk holds the plugin to this; what it does within it is up to the plugin.
          </p>
        </div>

        {error ? (
          <p
            className="border-t border-ink/10 bg-paper/60 px-6 pt-4 text-sm font-medium text-brick-text"
            role="alert"
          >
            {error}
          </p>
        ) : null}
        <div
          className={`flex items-center justify-end gap-2 bg-paper/60 px-6 py-4${
            error ? "" : " border-t border-ink/10"
          }`}
        >
          <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>
            Cancel
          </Button>
          <Button
            type="button"
            disabled={busy}
            className="min-w-[7.5rem]"
            onClick={() =>
              void onApprove({
                scopes,
                turnOff: turnsOff,
                networkMode,
                domains: networkMode === "deny" ? [] : selectedDomains,
                tcp: networkMode === "deny" ? [] : tcp,
                addressCidrs: networkMode === "deny" ? [] : addressCidrs,
                allowUndeclaredPublicRedirects:
                  networkMode === "deny" ? false : allowUndeclaredPublicRedirects,
                ownUserAgentHosts: networkMode === "deny" ? [] : ownUserAgentHosts,
                bindings,
                hostFileTargets: Object.fromEntries(
                  Object.entries(hostFileTargets).filter(([path]) =>
                    bindings.includes(`${HOST_FILE_TOKEN_PREFIX}${path}`),
                  ),
                ),
                // A binding without both a destination and a folder is
                // approved but not handed to the plugin until it has them.
                bucketTargets: Object.fromEntries(
                  Object.entries(bucketTargets)
                    .filter(
                      ([name, target]) =>
                        bindings.includes(`${BUCKET_TOKEN_PREFIX}${name}`) &&
                        target.destination !== "" &&
                        target.prefix.trim() !== "",
                    )
                    .map(([name, target]) => [
                      name,
                      { destination: target.destination, prefix: target.prefix.trim() },
                    ]),
                ),
                compatibilityFlags: isWorkerd ? compatibilityFlags : [],
                cpuMs: isWorkerd ? parsePositiveInt(cpuMs, limits.max_cpu_ms) : undefined,
                subrequests: isWorkerd
                  ? parsePositiveInt(subrequests, limits.max_subrequests)
                  : undefined,
                diskMib: parsePositiveInt(diskMib, limits.max_disk_mib),
                memoryMib: parsePositiveInt(memoryMib, limits.max_memory_mib),
                cpuCores: isWorkerd ? undefined : cpuCores,
                extraProcesses: isWorkerd
                  ? undefined
                  : parseNonNegInt(extraProcesses, limits.max_extra_processes),
                settingDestinations:
                  networkMode === "deny"
                    ? []
                    : settingRows.flatMap((row) =>
                        row.destination && settingSelection.has(settingDestinationKey(row))
                          ? [{ setting: row.setting, destination: row.destination }]
                          : [],
                      ),
              })
            }
          >
            {busy ? "Saving…" : turnsOff ? "Turn off" : accepted ? "Save" : "Accept"}
          </Button>
        </div>
      </div>
    </div>
  );
}

/**
 * One binding token as the consent form names it: the token itself, or for
 * a host value, what the host reads and from where.
 */
function BindingName({
  token,
  pluginId,
  metricsBlobs,
}: {
  token: string;
  pluginId?: string;
  metricsBlobs?: Record<string, string[]> | null;
}) {
  const { label, detail } = bindingLabel(token, pluginId, metricsBlobs);
  return (
    <span>
      {label}
      {detail ? <span className="ml-1.5 font-mono text-[12px] text-ink/80">{detail}</span> : null}
    </span>
  );
}
