import { useCallback, useState } from "react";
import { fetchFacetValues, type WorkFormat } from "@/lib/api";
import { parseFormat } from "@/lib/formats";
import { useLoad, useNewestRead } from "@/lib/hooks";
import { useLiveRefresh } from "@/lib/live";

/**
 * The formats the library has titles in, read again when it changes.
 *
 * @param reads - Changes when they should be read again now.
 * @returns The formats, `null` until they are read. A read that fails keeps
 *   those of the one before; without one, none are known.
 */
export function useLibraryFormats(reads: number): readonly WorkFormat[] | null {
  const [formats, setFormats] = useState<readonly WorkFormat[] | null>(null);
  const startRead = useNewestRead();
  const load = useCallback(async () => {
    void reads;
    const isNewest = startRead();
    try {
      const { values } = await fetchFacetValues("format");
      if (!isNewest()) return;
      const next = values.flatMap(({ value, works }) => {
        const format = works > 0 ? parseFormat(value) : null;
        return format ? [format] : [];
      });
      setFormats((was) => (was?.join() === next.join() ? was : next));
    } catch {
      // The tabs stay as they are; the list says when the library is away.
      if (isNewest()) setFormats((was) => was ?? []);
    }
  }, [reads, startRead]);
  useLoad(load);
  useLiveRefresh(["library"], load, { pollMs: 0 });
  return formats;
}
