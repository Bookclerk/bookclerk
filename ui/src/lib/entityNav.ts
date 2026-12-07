import { createContext, useContext } from "react";
import { pathForEntity, type EntityRoute } from "@/lib/routes";

/** Opens a series, author or narrator page. */
export type OpenEntity = (route: EntityRoute) => void;

/**
 * Opens the page with a full load, for a surface outside the app shell
 * (a story, say), where no provider gives the in-app navigation.
 *
 * @param route - The page to open.
 */
function loadEntityPage(route: EntityRoute): void {
  window.location.assign(pathForEntity(route));
}

/**
 * How a name link opens its page: the app shell provides in-app
 * navigation (a history entry, no reload).
 */
export const EntityNavContext = createContext<OpenEntity>(loadEntityPage);

/**
 * The function that opens a series, author or narrator page.
 *
 * @returns The app's navigation, or a full page load outside the app.
 */
export function useOpenEntity(): OpenEntity {
  return useContext(EntityNavContext);
}
