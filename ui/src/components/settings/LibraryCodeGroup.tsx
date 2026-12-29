import { useEffect, useState } from "react";
import { LinkCodeRow } from "@/components/settings/LinkCodeRow";
import { Group } from "@/components/settings/rows";
import {
  fetchLibraryLinkCodes,
  makeLibraryLinkCode,
  type LinkCodeOffer,
} from "@/lib/connectedServices";

/**
 * A plugin's page: connects something the plugin serves for everyone, such
 * as a chat server, to the library by a code. Hidden for a plugin that takes
 * no such code or does not run.
 *
 * @param props - `pluginKey` is the plugin's key.
 */
export function LibraryCodeGroup({ pluginKey }: { pluginKey: string }) {
  const [offer, setOffer] = useState<LinkCodeOffer | null>(null);

  useEffect(() => {
    let cancelled = false;
    fetchLibraryLinkCodes()
      .then((offers) => {
        if (!cancelled) setOffer(offers.find((one) => one.plugin_key === pluginKey) ?? null);
      })
      // Without the list there is nothing to offer; the page still works.
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [pluginKey]);

  if (!offer) return null;
  return (
    <Group
      title="Connect to this library"
      sub="Whoever types the code connects that place for everyone in it, so give it only to someone you trust with that."
    >
      <LinkCodeRow offer={offer} label={`Connect ${offer.name}`} make={makeLibraryLinkCode} />
    </Group>
  );
}
