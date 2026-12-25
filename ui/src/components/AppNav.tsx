import { Bookmark, ChartColumn, Compass, Library, type LucideIcon } from "lucide-react";
import type { AppView, AuthMeUser, AuthRole } from "@/lib/api";
import { inAppClick } from "@/lib/links";
import { PRIMARY_LINKS, primaryViewFor } from "@/lib/nav";
import { pathForView } from "@/lib/routes";
import { cn } from "@/lib/utils";

/**
 * What the navigation needs to know about the page and who is signed in.
 */
export interface AppNavProps {
  /** Currently active app view. */
  view: AppView;
  /** In-app navigation callback (history is updated by the parent). */
  onNavigate: (view: AppView) => void;
  /** Signed-in start page (`user_preferences.default_view`). */
  defaultView: AppView;
  /** Effective session role (Settings is available to all signed-in roles). */
  role?: AuthRole;
  /** Whether the session administers nodes (adds Status to the links). */
  administersNodes?: boolean;
  /** The signed-in person; none for the operator token alone. */
  user?: AuthMeUser | null;
}

/** The icon beside each primary page's name in the phone's tab bar. */
const TAB_ICONS: Partial<Record<AppView, LucideIcon>> = {
  discover: Compass,
  library: Library,
  wishlist: Bookmark,
  stats: ChartColumn,
};

/**
 * The `aria-current` of a primary link: the page itself, or a page inside it.
 *
 * @param view - The page showing.
 * @param link - The link's page.
 */
function currentState(view: AppView, link: AppView): "page" | "true" | undefined {
  if (view === link) return "page";
  return primaryViewFor(view) === link ? "true" : undefined;
}

/**
 * The primary links across the top bar on a wide screen, and on a phone
 * held sideways, which has no height to spare for a bar along the bottom.
 *
 * @param props - Current view and navigate callback.
 */
export function AppNav({ view, onNavigate }: Pick<AppNavProps, "view" | "onNavigate">) {
  return (
    <nav aria-label="Main" className="hidden items-center gap-1 md:flex short:flex">
      {PRIMARY_LINKS.map((link) => {
        const current = currentState(view, link.id);
        return (
          <a
            key={link.id}
            href={pathForView(link.id)}
            onClick={inAppClick(() => onNavigate(link.id))}
            aria-current={current}
            className={cn(
              "rounded-t-md border-b-2 px-3 py-1.5 short:px-2 transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal",
              current
                ? "border-teal font-semibold text-ink"
                : "border-transparent text-ink/70 hover:bg-ink/5 hover:text-ink",
            )}
          >
            {link.label}
          </a>
        );
      })}
    </nav>
  );
}

/**
 * The primary links along the bottom of an upright phone's screen, within
 * reach of the thumb.
 *
 * @param props - Current view and navigate callback.
 */
export function AppTabBar({ view, onNavigate }: Pick<AppNavProps, "view" | "onNavigate">) {
  return (
    <nav
      aria-label="Main"
      className="flex shrink-0 border-t border-ink/15 bg-bar pb-[env(safe-area-inset-bottom)] md:hidden short:hidden"
    >
      {PRIMARY_LINKS.map((link) => {
        const current = currentState(view, link.id);
        const Icon = TAB_ICONS[link.id];
        return (
          <a
            key={link.id}
            href={pathForView(link.id)}
            onClick={inAppClick(() => onNavigate(link.id))}
            aria-current={current}
            className={cn(
              "flex flex-1 flex-col items-center gap-0.5 py-1.5 text-xs transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
              current ? "font-semibold text-teal-text" : "text-ink/70 hover:text-ink",
            )}
          >
            {Icon ? <Icon className="h-5 w-5" aria-hidden /> : null}
            {link.label}
          </a>
        );
      })}
    </nav>
  );
}
