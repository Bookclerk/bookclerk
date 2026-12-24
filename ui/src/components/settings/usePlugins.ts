import { useCallback, useState } from "react";
import type { PluginConsentGrantDraft } from "@/components/PluginConsentDialog";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import {
  approvePluginConsent,
  fetchPluginConsent,
  fetchPluginInstanceConfig,
  isApiError,
  putPluginDeployment,
  putPluginInstanceConfig,
  type PluginConsentResponse,
  type PluginSettingOption,
  type PluginSettingsGroup,
  type SettingsResponse,
} from "@/lib/api";
import { useLatest, useLoadOn } from "@/lib/hooks";
import { documentValue, pluginConsentKey, pluginOn } from "@/lib/plugins";
import { inexactNumberSetting } from "@/lib/settingsTable";

/** The consent dialog, while it is open. */
export interface ConsentPrompt {
  /** What the plugin asks for and what it was allowed. */
  consent: PluginConsentResponse;
  /** The plugin to turn on once it is allowed; `null` when only its permission is being looked at. */
  turnOn: PluginSettingsGroup | null;
}

/** The plugins of this server and what a page can do with them. */
export interface Plugins {
  /** Each plugin's consent, by {@link pluginConsentKey}; one not read yet is missing. */
  consents: Readonly<Record<string, PluginConsentResponse>>;
  /** The consent dialog, or `null` while it is closed. */
  prompt: ConsentPrompt | null;
  /** True while the dialog's answer is being stored. */
  approving: boolean;
  /** Why the dialog's answer was refused. */
  promptError: string | null;
  /** Turns a plugin on or off on this branch; asks for its permission first where that is missing. */
  setOn: (plugin: PluginSettingsGroup, on: boolean) => Promise<void>;
  /** Opens a plugin's consent dialog. */
  openConsent: (plugin: PluginSettingsGroup) => Promise<void>;
  /** Closes the dialog without an answer. */
  closeConsent: () => void;
  /** Stores the dialog's answer, and turns the plugin on when that was the reason to ask. */
  approve: (grant: PluginConsentGrantDraft) => Promise<void>;
  /** Saves one setting of a plugin. */
  saveOption: (
    plugin: PluginSettingsGroup,
    option: PluginSettingOption,
    value: string,
  ) => Promise<boolean>;
}

/** Every plugin's consent; one that cannot be read is left out. */
async function readConsents(
  settings: SettingsResponse,
): Promise<Record<string, PluginConsentResponse>> {
  const read = await Promise.all(
    settings.plugins.map(async (plugin) => {
      try {
        const consent = await fetchPluginConsent(plugin.id, plugin.plugin_key);
        return [[pluginConsentKey(plugin), consent] as const];
      } catch {
        return [];
      }
    }),
  );
  return Object.fromEntries(read.flat());
}

/**
 * Stores one setting in a plugin instance's document.
 *
 * The document is read again first, so what someone else changed meanwhile
 * stays, and written at that revision.
 */
async function writeInstanceOption(
  plugin: PluginSettingsGroup,
  instanceId: string,
  option: PluginSettingOption,
  value: string,
): Promise<void> {
  const document = await fetchPluginInstanceConfig(instanceId);
  const settings = { ...document.settings };
  const secrets: Record<string, string> = {};
  if (option.secret) {
    secrets[option.key] = value;
  } else {
    const stored = documentValue(option, value);
    if (stored === null) delete settings[option.key];
    else settings[option.key] = stored;
  }
  const inexact = inexactNumberSetting(settings);
  if (inexact) {
    throw new Error(
      `The ${plugin.id} setting ${inexact} holds a number too large to save from this page. Change it with the command line instead.`,
    );
  }
  await putPluginInstanceConfig(instanceId, {
    expected_revision: document.revision,
    settings,
    secret_refs: document.secret_refs,
    secrets,
  });
}

/**
 * What the Plugins page and each plugin's own page do: consent, turning on
 * and off, and saving settings.
 *
 * @param server - The server's settings, which list the plugins.
 * @param onSessionExpired - Called on a 401.
 * @returns See {@link Plugins}.
 */
export function usePlugins(server: ServerSettings, onSessionExpired: () => void): Plugins {
  const { settings, run, setError } = server;
  const [consents, setConsents] = useState<Record<string, PluginConsentResponse>>({});
  const [prompt, setPrompt] = useState<ConsentPrompt | null>(null);
  const [approving, setApproving] = useState(false);
  const [promptError, setPromptError] = useState<string | null>(null);
  const expired = useLatest(onSessionExpired);
  const latest = useLatest(settings);

  // A saved setting can name a new address to allow, so consents are read
  // again with every new reading of the settings.
  useLoadOn(settings, async () => {
    if (!settings) return;
    const read = await readConsents(settings);
    if (latest.current === settings) setConsents(read);
  });

  const ask = useCallback(
    async (plugin: PluginSettingsGroup, turnOn: boolean) => {
      setError(null);
      setPromptError(null);
      try {
        const consent = await fetchPluginConsent(plugin.id, plugin.plugin_key);
        setConsents((current) => ({ ...current, [pluginConsentKey(plugin)]: consent }));
        // Accepting a plugin for the first time turns it on, wherever the
        // dialog was opened from.
        const first =
          !consent.existing &&
          !pluginOn(plugin) &&
          Boolean(plugin.plugin_instance_id) &&
          !plugin.placement;
        setPrompt({ consent, turnOn: turnOn || first ? plugin : null });
      } catch (err) {
        if (isApiError(err) && err.status === 401) {
          expired.current();
          return;
        }
        setError(err instanceof Error ? err.message : "What it may do could not be read.");
      }
    },
    [expired, setError],
  );

  const deploy = useCallback(
    async (plugin: PluginSettingsGroup, desired: "present" | "absent") => {
      const instanceId = plugin.plugin_instance_id;
      const nodeId = latest.current?.effective?.["node.id"];
      if (!instanceId || !nodeId) {
        setError("This branch has not finished starting. Try again in a moment.");
        return;
      }
      let needsConsent = false;
      await run(async () => {
        try {
          await putPluginDeployment(instanceId, nodeId, desired, plugin.deployment?.revision);
        } catch (err) {
          if (!isApiError(err) || err.code !== "consent_required") throw err;
          needsConsent = true;
        }
      }, "The plugin could not be changed.");
      if (needsConsent) await ask(plugin, true);
    },
    [ask, latest, run, setError],
  );

  const setOn = useCallback(
    async (plugin: PluginSettingsGroup, on: boolean) => {
      if (!on) {
        await deploy(plugin, "absent");
        return;
      }
      // The server turns on a plugin that was not allowed yet too, and it then
      // does not run, so a consent that is not read yet is read first.
      const key = pluginConsentKey(plugin);
      let consent = consents[key];
      if (!consent) {
        setError(null);
        try {
          consent = await fetchPluginConsent(plugin.id, plugin.plugin_key);
        } catch (err) {
          if (isApiError(err) && err.status === 401) expired.current();
          else setError(err instanceof Error ? err.message : "What it may do could not be read.");
          return;
        }
        const read = consent;
        setConsents((current) => ({ ...current, [key]: read }));
      }
      if (consent.covered) await deploy(plugin, "present");
      else await ask(plugin, true);
    },
    [ask, consents, deploy, expired, setError],
  );

  const openConsent = useCallback((plugin: PluginSettingsGroup) => ask(plugin, false), [ask]);

  const closeConsent = useCallback(() => {
    setPrompt(null);
    setPromptError(null);
  }, []);

  const approve = useCallback(
    async (grant: PluginConsentGrantDraft) => {
      if (!prompt) return;
      const { consent, turnOn } = prompt;
      const { settingDestinations, turnOff, ...fields } = grant;
      setApproving(true);
      setPromptError(null);
      try {
        await approvePluginConsent(
          consent.plugin_id,
          fields,
          consent.plugin_key,
          settingDestinations,
          turnOff,
        );
      } catch (err) {
        if (isApiError(err) && err.status === 401) expired.current();
        else setPromptError(err instanceof Error ? err.message : "Your answer was not saved.");
        return;
      } finally {
        setApproving(false);
      }
      setPrompt(null);
      // An answer without a scope the plugin needs has turned it off.
      if (turnOn && !turnOff && !pluginOn(turnOn)) await deploy(turnOn, "present");
      // Reading the settings again reads the consents again too.
      else await run(() => Promise.resolve(), "The settings could not be read again.");
    },
    [deploy, expired, prompt, run],
  );

  const saveOption = useCallback(
    (plugin: PluginSettingsGroup, option: PluginSettingOption, value: string) => {
      const instanceId = plugin.plugin_instance_id;
      // A database adapter's settings are the server's own, by their full key.
      if (!instanceId) return server.save({ [option.key]: value });
      return run(
        () => writeInstanceOption(plugin, instanceId, option, value),
        `${option.label} could not be saved.`,
      );
    },
    [run, server],
  );

  return {
    consents,
    prompt,
    approving,
    promptError,
    setOn,
    openConsent,
    closeConsent,
    approve,
    saveOption,
  };
}
