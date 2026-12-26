import { createContext, useContext, useEffect, useState } from "react";
import { fetchPluginNames } from "@/lib/api";
import { NO_PLUGIN_NAMES, type PluginNames } from "@/lib/pluginNames";

/**
 * The plugins' names, for the parts of a page that show its records;
 * `null` until the page has read them.
 */
export const PluginNamesContext = createContext<PluginNames | null>(null);

/**
 * The plugins' names, from the page that read them.
 *
 * @returns The names; none before they are read.
 */
export function usePluginNames(): PluginNames {
  return useContext(PluginNamesContext) ?? NO_PLUGIN_NAMES;
}

/**
 * Reads the plugins' names once, when the page opens.
 *
 * @param wanted - Whether whoever is signed in may read them and the page
 *   has a use for them.
 * @returns The names; `null` until they are read, and none when they cannot
 *   be, so plugins then go by their short names.
 */
export function useReadPluginNames(wanted = true): PluginNames | null {
  const [names, setNames] = useState<PluginNames | null>(null);
  useEffect(() => {
    if (!wanted) return;
    let gone = false;
    fetchPluginNames().then(
      (read) => {
        if (!gone) setNames(read);
      },
      () => {
        if (!gone) setNames(NO_PLUGIN_NAMES);
      },
    );
    return () => {
      gone = true;
    };
  }, [wanted]);
  return names;
}
