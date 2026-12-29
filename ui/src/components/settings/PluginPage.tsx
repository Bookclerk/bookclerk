import { Bell, Globe, HardDrive, Layers, Shield } from "lucide-react";
import { NotifierMessagesGroup } from "@/components/DeliveryLog";
import { DeliverabilityPanel } from "@/components/DeliverabilityPanel";
import { GuidedSetupPanel } from "@/components/GuidedSetupPanel";
import { PlacementPanel } from "@/components/PlacementPanel";
import { FillRow } from "@/components/settings/FillRow";
import { LibraryCodeGroup } from "@/components/settings/LibraryCodeGroup";
import { PluginLogo } from "@/components/settings/PluginLogo";
import { PluginOptionRow } from "@/components/settings/PluginOptionRow";
import {
  BackLink,
  Group,
  Note,
  PageMessages,
  SettingsTitle,
  SwitchRow,
  type BackTarget,
} from "@/components/settings/rows";
import type { Plugins } from "@/components/settings/usePlugins";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import { Button } from "@/components/ui/button";
import type { PluginConsentResponse, PluginSettingsGroup, SettingsResponse } from "@/lib/api";
import {
  enabledOption,
  findPlugin,
  pluginConsentKey,
  pluginKind,
  PLUGIN_KINDS,
  pluginLoaded,
  pluginName,
  pluginOn,
  pluginPermissions,
  pluginRef,
  pluginRuns,
  pluginState,
  pluginVersionLine,
  type PluginPermission,
} from "@/lib/plugins";
import { pluginOrigin } from "@/lib/pluginNames";
import { pathForSettings } from "@/lib/settingsPages";
import { summarizeStorageSync } from "@/lib/storageSync";

/** The icon beside each part of a permission. */
const PERMISSION_ICONS: Record<PluginPermission["icon"], typeof Globe> = {
  network: Globe,
  events: Bell,
  bindings: Layers,
  resources: HardDrive,
};

/** The way back to the list of plugins. */
function backTo(onOpenPlugins: () => void): BackTarget {
  return { label: "Plugins", href: pathForSettings({ page: "plugins" }), onOpen: onOpenPlugins };
}

/** The plugin's name on its own colours, when it sets them. */
function Plate({
  plugin,
  consent,
}: {
  plugin: PluginSettingsGroup;
  consent: PluginConsentResponse | undefined;
}) {
  const brand = consent?.brand;
  const colours = brand?.bg && brand.fg ? { background: brand.bg, color: brand.fg } : undefined;
  // What it says of itself, or what kind of plugin it is when it says nothing.
  const about =
    plugin.description || PLUGIN_KINDS.find((one) => one.kind === pluginKind(plugin))?.one;
  return (
    <div
      className={
        colours
          ? "flex flex-wrap items-center gap-4 rounded-2xl p-4.5"
          : "flex flex-wrap items-center gap-4 rounded-2xl bg-card p-4.5 text-ink shadow-sm ring-1 ring-ink/5"
      }
      style={colours}
    >
      <PluginLogo plugin={plugin} brand={brand} large />
      <div className="min-w-0 flex-1 basis-44">
        <h1 className="font-display text-3xl font-semibold [overflow-wrap:anywhere]">
          {pluginName(plugin)}
        </h1>
        {about ? <p className="max-w-[70ch] text-base/5.5">{about}</p> : null}
      </div>
    </div>
  );
}

/** What the plugin may do, with the dialog to change it. */
function PermissionGroup({
  consent,
  busy,
  onReview,
}: {
  consent: PluginConsentResponse | undefined;
  busy: boolean;
  onReview: () => void;
}) {
  const accepted = consent?.existing?.approvedAt;
  return (
    <Group title="Permission">
      {consent
        ? pluginPermissions(consent).map(({ icon, label, detail }) => {
            const Icon = PERMISSION_ICONS[icon];
            return (
              <div key={label} className="flex items-start gap-3.5 py-3.5 text-base/5.5">
                <Icon className="mt-px h-5 w-5 shrink-0 text-teal-text" aria-hidden />
                <div className="min-w-0 flex-1">
                  <p className="font-semibold text-ink">{label}</p>
                  <p className="text-ink/70 [overflow-wrap:anywhere]">{detail}</p>
                </div>
              </div>
            );
          })
        : null}
      <div className="flex min-h-14 flex-wrap items-center justify-between gap-3 py-2.5 text-base/5.5">
        <p className="min-w-0 flex-1 basis-40 text-ink/70">
          {!consent
            ? "What it may do could not be read yet."
            : accepted
              ? `Accepted on ${new Date(accepted).toLocaleDateString(undefined, { dateStyle: "long" })}`
              : "Not accepted yet"}
        </p>
        <Button type="button" variant="secondary" disabled={busy} onClick={onReview}>
          <Shield className="h-4 w-4" aria-hidden />
          Review or change
        </Button>
      </div>
    </Group>
  );
}

/** A plugin's page once the settings are read and it was found. */
function PluginDetail({
  plugin,
  settings,
  server,
  plugins,
  onOpenActivity,
  onSessionExpired,
}: {
  plugin: PluginSettingsGroup;
  settings: SettingsResponse;
  server: ServerSettings;
  plugins: Plugins;
  onOpenActivity: () => void;
  onSessionExpired: () => void;
}) {
  const consent = plugins.consents[pluginConsentKey(plugin)];
  const on = pluginOn(plugin);
  const runs = pluginRuns(plugin);
  const state = pluginState(plugin, consent, pluginLoaded(settings.effective, plugin));
  const instance = Boolean(plugin.plugin_instance_id);
  const enabled = enabledOption(plugin);
  const options = plugin.settings.filter((option) => option.key !== enabled?.key);
  const sync = plugin.storage_sync ? summarizeStorageSync(plugin.storage_sync) : null;
  const origin = pluginOrigin(plugin.plugin_key ?? "");
  const asks = consent?.covered === false;
  const review = () => void plugins.openConsent(plugin);
  const changed = () =>
    server.run(() => Promise.resolve(), "The settings could not be read again.").then(() => {});
  return (
    <>
      {asks ? (
        <Note
          tone="warn"
          actions={
            <Button type="button" variant="secondary" disabled={server.busy} onClick={review}>
              Review
            </Button>
          }
        >
          <strong>
            {consent.existing
              ? "It asks for more than you allowed."
              : "It asks for your permission."}
          </strong>{" "}
          {consent.existing
            ? "Until you answer, it runs with what you accepted before."
            : "It cannot run before you accept."}
        </Note>
      ) : state.trouble ? (
        <Note tone="warn">
          <strong>{state.label}.</strong> {state.detail}
        </Note>
      ) : null}
      <Group label="Running">
        {instance ? (
          <SwitchRow
            label="On"
            sub={
              plugin.placement
                ? "Bookclerk chooses the branches it runs on, below"
                : on
                  ? `${state.label} on this branch`
                  : undefined
            }
            checked={on}
            disabled={server.busy || Boolean(plugin.placement)}
            onChange={(next) => void plugins.setOn(plugin, next)}
          />
        ) : (
          <div className="py-3.5 text-base/5.5">
            <p className="font-semibold text-ink">
              {on ? "This is the library's database" : "Not the library's database"}
            </p>
            <p className="max-w-[70ch] text-ink/70">
              To change databases, stop everything that writes to the library and follow the steps
              in the server guide.
            </p>
          </div>
        )}
        {sync ? (
          <div className="py-3.5 text-base/5.5">
            <p className="font-semibold text-ink">Changes made outside Bookclerk</p>
            <ul className="text-ink/70">
              {[sync.label, ...sync.details].map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          </div>
        ) : null}
        {(on || runs) && plugin.plugin_instance_id && pluginKind(plugin) === "storage" ? (
          <FillRow
            instanceId={plugin.plugin_instance_id}
            running={runs}
            onWait={server.reread}
            disabled={server.busy}
            onOpenActivity={onOpenActivity}
            onSessionExpired={onSessionExpired}
          />
        ) : null}
      </Group>
      {options.length > 0 ? (
        <Group title="Settings">
          {options.map((option) => (
            <PluginOptionRow
              key={option.key}
              plugin={plugin}
              option={option}
              // The database in use is changed with the server stopped.
              disabled={server.busy || (!instance && on)}
              onSave={(value) => plugins.saveOption(plugin, option, value)}
            />
          ))}
        </Group>
      ) : (
        <p className="text-ink/70">This plugin has no settings.</p>
      )}
      {instance ? (
        <>
          {plugin.plugin_key ? <LibraryCodeGroup pluginKey={plugin.plugin_key} /> : null}
          <GuidedSetupPanel
            plugin={plugin}
            onChanged={changed}
            onSessionExpired={onSessionExpired}
          />
          <NotifierMessagesGroup plugin={plugin} onSessionExpired={onSessionExpired} />
          <DeliverabilityPanel plugin={plugin} onSessionExpired={onSessionExpired} />
          <PlacementPanel plugin={plugin} busy={server.busy} run={server.run} />
        </>
      ) : null}
      <PermissionGroup consent={consent} busy={server.busy} onReview={review} />
      <div className="text-ink/70">
        <p>{pluginVersionLine(plugin)}</p>
        {origin ? <p className="[overflow-wrap:anywhere]">{origin}</p> : null}
      </div>
    </>
  );
}

/**
 * One plugin's page: whether it runs and where, its settings, its guided
 * setup and checks, and what it may do.
 *
 * @param props - `pluginId` is its reference from the address;
 *   `onOpenActivity` opens Activity, where a storage plugin's copying shows.
 */
export function PluginPage({
  pluginId,
  server,
  plugins,
  onOpenPlugins,
  onOpenActivity,
  onSessionExpired,
}: {
  pluginId: string;
  server: ServerSettings;
  plugins: Plugins;
  onOpenPlugins: () => void;
  onOpenActivity: () => void;
  onSessionExpired: () => void;
}) {
  const { settings } = server;
  const plugin = settings ? findPlugin(settings.plugins, pluginId) : undefined;
  if (!settings || !plugin) {
    return (
      <>
        <SettingsTitle
          title={server.loading ? "Plugin" : "Plugin not found"}
          back={backTo(onOpenPlugins)}
        />
        {server.loading ? (
          <p className="text-ink/70" role="status">
            Loading…
          </p>
        ) : (
          <Note
            tone="warn"
            actions={
              <Button type="button" variant="secondary" onClick={() => void server.refresh()}>
                Try again
              </Button>
            }
          >
            {server.loadError ?? "No plugin on this server has this address."}
          </Note>
        )}
      </>
    );
  }
  return (
    <>
      <div className="space-y-1.5">
        <BackLink {...backTo(onOpenPlugins)} />
        <Plate plugin={plugin} consent={plugins.consents[pluginConsentKey(plugin)]} />
      </div>
      {server.error || server.notice ? (
        <PageMessages error={server.error} notice={server.notice} />
      ) : null}
      <PluginDetail
        key={pluginRef(plugin, settings.plugins)}
        plugin={plugin}
        settings={settings}
        server={server}
        plugins={plugins}
        onOpenActivity={onOpenActivity}
        onSessionExpired={onSessionExpired}
      />
    </>
  );
}
