import { useState } from "react";
import type { PluginConsentBrand, PluginSettingsGroup } from "@/lib/api";
import { storeIconSrc } from "@/lib/catalogTitle";
import { useKeyChanged } from "@/lib/hooks";
import { pluginKind, pluginName } from "@/lib/plugins";
import { cn } from "@/lib/utils";

/** The logos to try, the plugin's own first, then the store's icon. */
function candidates(plugin: PluginSettingsGroup, brand: PluginConsentBrand | undefined): string[] {
  const kind = pluginKind(plugin);
  const store = kind === "stores" || kind === "players" ? storeIconSrc(plugin.id) : undefined;
  return [brand?.logo, plugin.logo, store].flatMap((src) => (src?.trim() ? [src.trim()] : []));
}

/**
 * A plugin's logo, or the start of its name in its own colours. The name
 * always stands beside it, so it is decoration to a screen reader.
 *
 * @param props - `large` is for the top of the plugin's page.
 */
export function PluginLogo({
  plugin,
  brand,
  large = false,
}: {
  plugin: PluginSettingsGroup;
  brand?: PluginConsentBrand;
  large?: boolean;
}) {
  const sources = candidates(plugin, brand);
  const [index, setIndex] = useState(0);
  // Another plugin, or a new logo, tries its first source again.
  const changed = useKeyChanged(sources.join("|"));
  if (changed) setIndex(0);
  const src = sources[index];
  const box = cn("shrink-0", large ? "h-16 w-16 rounded-2xl" : "h-10 w-10 rounded-[0.625rem]");
  if (!src) {
    return (
      <span
        aria-hidden="true"
        className={cn(
          box,
          "flex items-center justify-center bg-ink font-semibold uppercase text-paper",
          large ? "text-2xl" : "text-[0.9375rem]",
        )}
        style={brand?.bg && brand.fg ? { background: brand.bg, color: brand.fg } : undefined}
      >
        {pluginName(plugin).slice(0, 2)}
      </span>
    );
  }
  return (
    <img
      key={src}
      src={src}
      alt=""
      className={cn(box, "bg-white object-contain")}
      onError={() => setIndex((at) => at + 1)}
    />
  );
}
