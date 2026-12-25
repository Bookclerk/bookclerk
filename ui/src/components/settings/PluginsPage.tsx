import { Shield } from "lucide-react";
import { PluginLogo } from "@/components/settings/PluginLogo";
import { Group, Note, Switch } from "@/components/settings/rows";
import { ServerPageFrame } from "@/components/settings/ServerPageFrame";
import type { Plugins } from "@/components/settings/usePlugins";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import { Button } from "@/components/ui/button";
import type { PluginConsentResponse, PluginSettingsGroup } from "@/lib/api";
import { inAppClick } from "@/lib/links";
import {
  pluginConsentKey,
  pluginGroups,
  pluginLoaded,
  pluginName,
  pluginOn,
  pluginRef,
  pluginState,
} from "@/lib/plugins";
import { pathForSettings } from "@/lib/settingsPages";
import { cn } from "@/lib/utils";

/** What each row of the page needs beside its plugin. */
interface PluginRowProps {
  /** The plugin. */
  plugin: PluginSettingsGroup;
  /** Its consent, once read. */
  consent: PluginConsentResponse | undefined;
  /** Whether this server has it loaded. */
  loaded: boolean;
  /** While something is being saved. */
  busy: boolean;
  /** Opens the plugin's page. */
  onOpen: () => void;
  /** Opens the consent dialog. */
  onConsent: () => void;
  /** The address of its page. */
  href: string;
  /** Turns it on or off. */
  onChange: (on: boolean) => void;
}

/** One plugin: its logo and name, how it does, what it may do, and its switch. */
function PluginRow({
  plugin,
  href,
  consent,
  loaded,
  busy,
  onOpen,
  onConsent,
  onChange,
}: PluginRowProps) {
  const name = pluginName(plugin);
  const state = pluginState(plugin, consent, loaded);
  return (
    <div className="flex min-h-16 items-center gap-2 py-2 text-base/5">
      <a
        href={href}
        onClick={inAppClick(onOpen)}
        className="flex min-w-0 flex-1 items-center gap-3.5 self-stretch rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
      >
        <PluginLogo plugin={plugin} brand={consent?.brand} />
        <span className="flex min-w-0 flex-1 flex-col gap-x-3.5 @min-[34rem]:flex-row @min-[34rem]:items-center">
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="font-semibold text-ink [overflow-wrap:anywhere]">{name}</span>
            {plugin.description ? (
              <span className="max-w-[60ch] text-ink/70">{plugin.description}</span>
            ) : null}
            {state.detail && state.trouble ? (
              <span className="hidden max-w-[60ch] text-ink/70 @min-[34rem]:block">
                {state.detail}
              </span>
            ) : null}
          </span>
          <span
            className={cn(
              "@min-[34rem]:text-right",
              state.trouble ? "font-semibold text-brick-text" : "text-ink/70",
            )}
          >
            {state.label}
          </span>
        </span>
      </a>
      <button
        type="button"
        aria-label={`What ${name} may do`}
        title={`What ${name} may do`}
        disabled={busy}
        onClick={onConsent}
        className={cn(
          "flex h-11 w-11 shrink-0 items-center justify-center rounded-md hover:bg-ink/5 focus-visible:outline-2 focus-visible:outline-teal disabled:opacity-50",
          consent?.covered === false ? "text-brick-text" : "text-ink",
        )}
      >
        <Shield className="h-5 w-5" aria-hidden />
      </button>
      {plugin.plugin_instance_id ? (
        <Switch
          aria-label={`${name} on this branch`}
          title={plugin.placement ? "Bookclerk chooses the branches it runs on" : undefined}
          checked={pluginOn(plugin)}
          disabled={busy || Boolean(plugin.placement)}
          onChange={onChange}
        />
      ) : (
        <span className="w-11.5 shrink-0" />
      )}
    </div>
  );
}

/**
 * Settings, Plugins: every plugin by what it is for. The shield beside each
 * opens what it may do, at any time.
 *
 * @param props - The server's settings, the plugins, and `onOpenPlugin`,
 *   which opens a plugin's page by its reference in the address.
 */
export function PluginsPage({
  server,
  plugins,
  onOpenPlugin,
}: {
  server: ServerSettings;
  plugins: Plugins;
  onOpenPlugin: (ref: string) => void;
}) {
  return (
    <ServerPageFrame
      title="Plugins"
      sub="Stores, storage and everything else Bookclerk connects to. The shield shows what a plugin may do, at any time."
      server={server}
    >
      {({ plugins: all, effective }) => {
        const consentOf = (plugin: PluginSettingsGroup) =>
          plugins.consents[pluginConsentKey(plugin)];
        const asking = all.filter(
          (plugin) => pluginOn(plugin) && consentOf(plugin)?.covered === false,
        );
        return (
          <>
            {asking.map((plugin) => (
              <Note
                key={pluginRef(plugin, all)}
                tone="warn"
                actions={
                  <Button
                    type="button"
                    variant="secondary"
                    disabled={server.busy}
                    onClick={() => void plugins.openConsent(plugin)}
                  >
                    Review
                  </Button>
                }
              >
                <strong>{pluginName(plugin)} asks for your permission.</strong> Until you answer, it
                runs with what you allowed before, or not at all.
              </Note>
            ))}
            {all.length === 0 ? (
              <p className="text-ink/70">No plugins were found on this server.</p>
            ) : (
              pluginGroups(all).map((group) => (
                <Group key={group.kind} title={group.label}>
                  {group.plugins.map((plugin) => (
                    <PluginRow
                      key={`${plugin.family}:${pluginRef(plugin, all)}`}
                      plugin={plugin}
                      href={pathForSettings({ page: "plugins", plugin: pluginRef(plugin, all) })}
                      consent={consentOf(plugin)}
                      loaded={pluginLoaded(effective, plugin)}
                      busy={server.busy}
                      onOpen={() => onOpenPlugin(pluginRef(plugin, all))}
                      onConsent={() => void plugins.openConsent(plugin)}
                      onChange={(on) => void plugins.setOn(plugin, on)}
                    />
                  ))}
                </Group>
              ))
            )}
          </>
        );
      }}
    </ServerPageFrame>
  );
}
