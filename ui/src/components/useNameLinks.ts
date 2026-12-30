/**
 * How the author, narrator and series names of a book open their pages.
 *
 * @module
 */
import { useEffect, useState } from "react";
import type { WorkEntities } from "@/lib/api";
import { namedEntity } from "@/lib/entityNames";
import { useOpenEntity } from "@/lib/entityNav";
import { useLatest } from "@/lib/hooks";
import { entityRoute, type EntityRoute } from "@/lib/routes";

/** What a linked name or genre on a book's page is. */
export type MetaSearchKind = "authors" | "narrators" | "series" | "genres";

/**
 * Opens a search for one name or genre of a book.
 *
 * @param kind - What the value is.
 * @param value - The value as shown (a genre's name).
 * @param conceptId - For a genre from the vocabulary, its concept id, which
 *   the Library's genre filter takes; stores search by `value` instead.
 */
export type MetaSearch = (kind: MetaSearchKind, value: string, conceptId?: string) => void;

/**
 * The page a name opens, when the work's names list it.
 *
 * @param names - The names the library has pages for, once read.
 * @param kind - What the name is.
 * @param value - The name as shown.
 * @returns Its page, or null.
 */
export function entityRouteFor(
  names: WorkEntities | null,
  kind: MetaSearchKind,
  value: string,
): EntityRoute | null {
  if (!names || kind === "genres") return null;
  const found = namedEntity(names[kind], value);
  return found ? entityRoute(kind, found.id) : null;
}

/** A name pressed before it is known whether it has a page. */
export interface PressedName {
  /** What the name is. */
  kind: MetaSearchKind;
  /** The name as it was shown when pressed. */
  value: string;
}

/** How the names of a book open their pages. */
export interface NameLinks {
  /** The names the library has pages for, once read. */
  names: WorkEntities | null;
  /** The pressed name that waits for them. */
  pressed: PressedName | null;
  /** Presses a name that has no page as far as is known. */
  onPress: (name: PressedName) => void;
}

/**
 * How a book's names open: each its page when the library has one, else a
 * search. A name pressed while the names are still being read waits, then
 * opens whichever it turns out to be. The press is kept here, not in the
 * name's own button, since the store's answer may spell the name anew.
 *
 * @param names - The names the library has pages for, once read.
 * @param namesBusy - Whether they are still being read.
 * @param onSearch - Opens a search for a name without a page.
 * @returns What a name of the book takes.
 */
export function useNameLinks(
  names: WorkEntities | null,
  namesBusy: boolean,
  onSearch: MetaSearch,
): NameLinks {
  const open = useOpenEntity();
  const [pressed, setPressed] = useState<PressedName | null>(null);
  const follow = useLatest(({ kind, value }: PressedName) => {
    setPressed(null);
    const route = entityRouteFor(names, kind, value);
    if (route) open(route);
    else onSearch(kind, value);
  });
  useEffect(() => {
    if (pressed && !namesBusy) follow.current(pressed);
  }, [pressed, namesBusy, follow]);
  return { names, pressed, onPress: setPressed };
}
