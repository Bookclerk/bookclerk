import { useEffect, useId, useRef, useState } from "react";
import {
  Activity,
  GitBranchPlus,
  HeartPulse,
  LogOut,
  Settings,
  SlidersHorizontal,
  Settings2,
  Store,
  type LucideIcon,
} from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { ThemePreferenceControl } from "@/components/ThemeProvider";
import { UserAvatar } from "@/components/UserAvatar";
import { usePreferences } from "@/components/usePreferences";
import { useTheme } from "@/components/useTheme";
import { patchPreferences, type AppView } from "@/lib/api";
import { useKeyChanged } from "@/lib/hooks";
import { inAppClick } from "@/lib/links";
import { accountLinksForRole } from "@/lib/nav";
import { pathForView } from "@/lib/routes";
import type { ThemePreference } from "@/lib/theme";
import { cn } from "@/lib/utils";

/** The icon beside each page's name in the menu. */
const PAGE_ICONS: Partial<Record<AppView, LucideIcon>> = {
  taste: SlidersHorizontal,
  accounts: Store,
  settings: Settings,
  status: HeartPulse,
  observability: Activity,
};

/** One row of the menu, link or button. */
const rowClass =
  "flex w-full items-center gap-2.5 rounded-md px-3 py-2 text-left text-sm transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal";

/** A row that is not the page showing. */
const restingRowClass = "text-ink/80 hover:bg-ink/5 hover:text-ink";

/**
 * The menu behind the signed-in person's picture: every page that is not a
 * primary one, preferences, the appearance, and signing out.
 *
 * It is a panel the button discloses rather than an ARIA menu, since it
 * holds links and a radio group: Tab moves through it, Escape closes it and
 * returns to the button, and a press outside closes it.
 *
 * @param props - The navigation, `onAddBranch` when the person can add a
 *   branch of their own, and `onSignOut`.
 */
export function AccountMenu({
  nav,
  onAddBranch,
  onSignOut,
}: {
  nav: AppNavProps;
  onAddBranch?: () => void;
  onSignOut: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [themeFailed, setThemeFailed] = useState(false);
  const { openPreferences } = usePreferences();
  const { preference, setPreference } = useTheme();
  const panelId = useId();
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  /** The last appearance save, so that the next one waits for it. */
  const saving = useRef(Promise.resolve());
  const { user } = nav;
  const name = user
    ? user.display_name?.trim() || user.login_name?.trim() || `User ${user.id}`
    : "Operator";

  // Moving to another view closes the menu.
  const viewChanged = useKeyChanged(nav.view);
  if (viewChanged && open) setOpen(false);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setOpen(false);
      trigger.current?.focus();
    };
    document.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  /**
   * Closes the menu, then does what the row says. The button takes focus
   * first, so a dialog the row opens hands focus back to it.
   */
  function choose(action: () => void) {
    setOpen(false);
    trigger.current?.focus();
    action();
  }

  /**
   * Applies an appearance at once and keeps it for the person's other
   * devices. Saves go one at a time in the order chosen, so the last choice
   * is the one kept.
   */
  function changeTheme(next: ThemePreference) {
    setPreference(next);
    saving.current = saving.current.then(async () => {
      try {
        await patchPreferences({ theme: next });
        setThemeFailed(false);
      } catch {
        setThemeFailed(true);
      }
    });
  }

  return (
    <div className="relative" ref={root}>
      <button
        type="button"
        ref={trigger}
        onClick={() => setOpen((o) => !o)}
        aria-label={`Account menu, ${name}`}
        title={name}
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        className="flex rounded-full p-0.5 hover:bg-ink/10 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
      >
        <UserAvatar
          userId={user?.id}
          label={name}
          hasAvatar={user?.has_avatar}
          avatarSource={user?.avatar_source}
          gravatarHash={user?.gravatar_hash}
          ssoPictures={user?.sso_pictures}
          className="h-9 w-9 text-sm"
        />
      </button>
      {open ? (
        <div
          id={panelId}
          role="group"
          aria-label="Account menu"
          className="absolute right-0 top-full z-50 mt-2 max-h-[calc(100dvh-9rem)] w-[min(17rem,calc(100vw-1.5rem))] divide-y divide-ink/10 overflow-y-auto rounded-lg border border-ink/15 bg-bar text-ink shadow-xl"
        >
          <p className="truncate px-5 py-3 font-semibold">{name}</p>
          <nav aria-label="Account" className="p-2">
            {accountLinksForRole(nav.role, nav.administersNodes).map((link) => {
              const Icon = PAGE_ICONS[link.id];
              const current = nav.view === link.id;
              return (
                <a
                  key={link.id}
                  href={pathForView(link.id)}
                  onClick={(e) => inAppClick(() => choose(() => nav.onNavigate(link.id)))(e)}
                  aria-current={current ? "page" : undefined}
                  className={cn(
                    rowClass,
                    current ? "bg-teal/15 font-semibold text-ink" : restingRowClass,
                  )}
                >
                  {Icon ? <Icon className="h-4 w-4 shrink-0" aria-hidden /> : null}
                  {link.label}
                </a>
              );
            })}
          </nav>
          <div className="p-2">
            <button
              type="button"
              aria-haspopup="dialog"
              className={cn(rowClass, restingRowClass)}
              onClick={() => choose(openPreferences)}
            >
              <Settings2 className="h-4 w-4 shrink-0" aria-hidden />
              Preferences
            </button>
            {onAddBranch ? (
              <button
                type="button"
                aria-haspopup="dialog"
                className={cn(rowClass, restingRowClass)}
                onClick={() => choose(onAddBranch)}
              >
                <GitBranchPlus className="h-4 w-4 shrink-0" aria-hidden />
                Add a branch
              </button>
            ) : null}
          </div>
          <div className="px-3 py-2.5">
            <ThemePreferenceControl compact value={preference} onChange={changeTheme} />
            {themeFailed ? (
              <p className="px-2 pt-1.5 text-xs text-brick-text" role="alert">
                Changed on this device only. It could not be saved to your account.
              </p>
            ) : null}
          </div>
          <div className="p-2">
            <button
              type="button"
              className={cn(rowClass, restingRowClass)}
              onClick={() => choose(onSignOut)}
            >
              <LogOut className="h-4 w-4 shrink-0" aria-hidden />
              Sign out
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
