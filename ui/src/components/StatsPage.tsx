import { useCallback, useEffect, useId, useState, type KeyboardEvent } from "react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { StatsEveryone } from "@/components/StatsEveryone";
import { StatsLibrary } from "@/components/StatsLibrary";
import { StatsYou } from "@/components/StatsYou";
import { TitleDetailModal } from "@/components/TitleDetailModal";
import { signOut, type AuthRole, type WorkSummary } from "@/lib/api";
import {
  STATS_PERIODS,
  STATS_TABS,
  readStatsAddress,
  rememberZone,
  writeStatsAddress,
  type StatsAddress,
  type StatsTab,
} from "@/lib/stats";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";

/**
 * The Stats page: what the patrons listen to together, what the viewer
 * listened to, and what the library holds. The part, the days and the
 * leaderboard's order are in the address, so a reload, a link and Back show
 * the same.
 *
 * @param props - Nav props, the session's role, whether somebody else is
 *   being impersonated (whose time zone then stays theirs), and what the
 *   viewer may do with a book they open.
 */
export function StatsPage({
  onLogout,
  nav,
  role,
  impersonating,
  library,
}: {
  onLogout: () => void;
  nav: AppNavProps;
  role?: AuthRole;
  impersonating: boolean;
  library: { canAcquire: boolean; canListen: boolean };
}) {
  const [address, setAddress] = useState<StatsAddress>(() =>
    readStatsAddress(window.location.search),
  );
  const [opened, setOpened] = useState<WorkSummary | null>(null);
  const viewer = nav.user?.id;
  // The operator token has no listening, so only the library is left to show.
  const isPatron = viewer !== undefined && role !== "operator";
  const tabs = isPatron ? STATS_TABS : STATS_TABS.filter(({ id }) => id === "library");
  const tab: StatsTab = isPatron ? address.tab : "library";
  const panelId = useId();

  useEffect(() => {
    const onPopState = () => setAddress(readStatsAddress(window.location.search));
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);

  useEffect(() => {
    if (viewer === undefined || impersonating) return;
    // Others then see days by a zone saved before, or UTC.
    void rememberZone(viewer).catch(() => undefined);
  }, [viewer, impersonating]);

  /** Shows another part, period or order, as a new page of the history. */
  const change = useCallback((edit: Partial<StatsAddress>) => {
    const next = { ...readStatsAddress(window.location.search), ...edit };
    const search = writeStatsAddress(window.location.search, next);
    if (search !== window.location.search) {
      window.history.pushState(null, "", `${window.location.pathname}${search}`);
    }
    setAddress(next);
  }, []);

  /** Moves between the tabs with the arrow keys, Home and End. */
  function onTabKey(event: KeyboardEvent<HTMLDivElement>) {
    const at = tabs.findIndex(({ id }) => id === tab);
    const to = {
      ArrowRight: (at + 1) % tabs.length,
      ArrowLeft: (at + tabs.length - 1) % tabs.length,
      Home: 0,
      End: tabs.length - 1,
    }[event.key];
    const next = to === undefined ? undefined : tabs[to];
    if (!next) return;
    event.preventDefault();
    change({ tab: next.id });
    event.currentTarget.querySelectorAll<HTMLButtonElement>("[role=tab]")[to ?? 0]?.focus();
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      {/* Focusable, so the page scrolls from the keyboard when nothing in it takes focus. */}
      <div
        className="flex-1 overflow-y-auto px-3 py-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/40 sm:px-5 short:py-3"
        tabIndex={0}
      >
        <main className={cn("space-y-5", pageWidthClass)}>
          <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
            <h1 className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-3xl short:text-xl">
              Stats
            </h1>
            {tabs.length > 1 ? (
              <div
                role="tablist"
                aria-label="Stats"
                className="flex border-b border-ink/10 sm:border-0"
                onKeyDown={onTabKey}
              >
                {tabs.map(({ id, label }) => (
                  <button
                    key={id}
                    type="button"
                    role="tab"
                    id={`${panelId}-${id}`}
                    aria-selected={tab === id}
                    aria-controls={panelId}
                    tabIndex={tab === id ? 0 : -1}
                    onClick={() => change({ tab: id })}
                    className={cn(
                      "border-b-2 px-3 py-2 transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
                      tab === id
                        ? "border-teal font-semibold text-ink"
                        : "border-transparent text-ink/70 hover:text-ink",
                    )}
                  >
                    {label}
                  </button>
                ))}
              </div>
            ) : null}
            {tab !== "library" ? (
              <div
                role="group"
                aria-label="Time"
                className="flex shrink-0 gap-0.5 rounded-lg bg-ink/8 p-1 text-sm sm:ml-auto"
              >
                {STATS_PERIODS.map(({ id, label }) => (
                  <button
                    key={id}
                    type="button"
                    aria-pressed={address.period === id}
                    onClick={() => change({ period: id })}
                    className={cn(
                      "rounded-md px-3 py-1.5 font-semibold whitespace-nowrap transition-colors focus-visible:outline-2 focus-visible:outline-teal",
                      address.period === id
                        ? "bg-card-strong text-ink shadow-sm"
                        : "text-ink/75 hover:text-ink",
                    )}
                  >
                    {label}
                  </button>
                ))}
              </div>
            ) : null}
          </div>

          <div
            id={panelId}
            role={tabs.length > 1 ? "tabpanel" : undefined}
            aria-labelledby={tabs.length > 1 ? `${panelId}-${tab}` : undefined}
          >
            {tab === "everyone" ? (
              <StatsEveryone
                period={address.period}
                order={address.order}
                viewer={viewer}
                onOrder={(order) => change({ order })}
                onOpen={setOpened}
                onLogout={onLogout}
              />
            ) : tab === "you" ? (
              <StatsYou
                period={address.period}
                onOpen={setOpened}
                onTaste={() => nav.onNavigate("taste")}
                onLogout={onLogout}
              />
            ) : (
              <StatsLibrary onOpen={setOpened} onLogout={onLogout} />
            )}
          </div>
        </main>
      </div>
      {opened ? (
        <TitleDetailModal
          key={opened.id}
          detail={{
            title: opened.title,
            authors: opened.authors,
            series: opened.series,
            series_index: opened.series_position,
            cover_path: opened.cover_path,
            held_work_id: opened.id,
            showCommerce: false,
          }}
          library={library}
          onClose={() => setOpened(null)}
        />
      ) : null}
    </div>
  );
}
