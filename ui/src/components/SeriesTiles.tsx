import { useState } from "react";
import { CoverStack } from "@/components/CoverFan";
import { EntityLinkButton } from "@/components/EntityLinkButton";
import { Button } from "@/components/ui/button";
import { countHeld } from "@/lib/entityText";
import type { SeriesTile } from "@/lib/personSections";

/** How many tiles show before the reader asks for the rest. */
const TILES_SHOWN = 12;

/**
 * An author's or narrator's series as tiles, each opening its page. Nothing
 * when there are none.
 *
 * @param props - The tiles, in order, and the list's accessible name.
 */
export function SeriesTiles({ series, label }: { series: readonly SeriesTile[]; label: string }) {
  const [all, setAll] = useState(false);
  if (series.length === 0) return null;
  const shown = all ? series : series.slice(0, TILES_SHOWN);
  return (
    <>
      <ul
        aria-label={label}
        className="grid grid-cols-[repeat(auto-fill,minmax(max(min(100%,18rem),calc((100%-2.5rem)/3)),1fr))] gap-x-5 gap-y-3.5"
      >
        {shown.map((tile) => (
          <li key={tile.id} className="min-w-0">
            <EntityLinkButton
              route={{ kind: "series", id: tile.id }}
              className="group flex h-full items-center gap-4 rounded-xl bg-card p-3 shadow-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
            >
              <CoverStack paths={tile.covers} books={tile.books} className="h-20 w-26" />
              <span className="flex min-w-0 flex-col">
                <span className="line-clamp-2 font-display text-lg leading-snug font-semibold text-ink group-hover:underline">
                  {tile.name}
                </span>
                <span className="text-sm text-ink/70">{countHeld(tile.books, tile.held)}</span>
              </span>
            </EntityLinkButton>
          </li>
        ))}
      </ul>
      {series.length > shown.length ? (
        <Button
          variant="secondary"
          className="min-h-11 self-start px-4"
          onClick={() => setAll(true)}
        >
          Show all {series.length} series
        </Button>
      ) : null}
    </>
  );
}
