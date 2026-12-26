import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { DashboardsTab } from "@/components/observability/DashboardsTab";
import { ExploreTab } from "@/components/observability/ExploreTab";
import { SqlTab } from "@/components/observability/SqlTab";
import { TraceTab } from "@/components/observability/TraceTab";
import { PageHeading } from "@/components/PageHeading";
import { PluginNamesContext, useReadPluginNames } from "@/components/usePluginNames";
import { signOut } from "@/lib/api";
import { listSql, RANGES, timeRange, type RangeKey } from "@/lib/observability";
import {
  readView,
  TABS,
  viewSearch,
  type ObservabilityTab,
  type ObservabilityView,
} from "@/lib/observabilityAddress";
import { NO_PLUGIN_NAMES } from "@/lib/pluginNames";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";

/**
 * What the page shows, kept in its address.
 *
 * @returns The view, and what opens another: `push` makes a step the Back
 *   button returns from, `replace` does not.
 */
function useAddress(): [
  ObservabilityView,
  (change: Partial<ObservabilityView>, how: "push" | "replace") => void,
] {
  const [view, setView] = useState(() => readView(window.location.search));
  useEffect(() => {
    const onPopState = () => setView((before) => readView(window.location.search, before));
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);
  function open(change: Partial<ObservabilityView>, how: "push" | "replace") {
    const next = { ...view, ...change };
    setView(next);
    const url = `${window.location.pathname}${viewSearch(next)}${window.location.hash}`;
    if (url === `${window.location.pathname}${window.location.search}${window.location.hash}`) {
      return;
    }
    if (how === "push") window.history.pushState(null, "", url);
    else window.history.replaceState(window.history.state, "", url);
  }
  return [view, open];
}

/**
 * How far back the page reads.
 *
 * @param props - The range and what picks another.
 */
function RangePicker({ value, onPick }: { value: RangeKey; onPick: (range: RangeKey) => void }) {
  return (
    <div
      role="group"
      aria-label="Time range"
      className="my-1 flex w-full rounded-lg bg-ink/5 p-0.75 ring-1 ring-ink/5 sm:w-auto"
    >
      {RANGES.map((range) => (
        <button
          key={range.key}
          type="button"
          aria-pressed={range.key === value}
          onClick={() => onPick(range.key)}
          className={cn(
            "min-h-9 flex-auto whitespace-nowrap rounded-md px-1 font-semibold sm:px-3 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-teal",
            range.key === value
              ? "bg-card text-ink shadow-sm"
              : "text-ink/70 hover:bg-ink/5 hover:text-ink",
          )}
        >
          {range.label}
        </button>
      ))}
    </div>
  );
}

/**
 * The page's tabs. The arrow keys move between them and Enter or Space
 * opens one, so passing over a tab reads nothing.
 *
 * @param props - The open tab and what opens another.
 */
function Tabs({
  value,
  onPick,
}: {
  value: ObservabilityTab;
  onPick: (tab: ObservabilityTab) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  function onKeyDown(event: KeyboardEvent) {
    // Alt and an arrow is the browser's Back.
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const tabs = [...(list.current?.querySelectorAll<HTMLElement>("[role=tab]") ?? [])];
    const at = tabs.findIndex((tab) => tab === document.activeElement);
    const to = {
      ArrowRight: (at + 1) % tabs.length,
      ArrowLeft: (at + tabs.length - 1) % tabs.length,
      Home: 0,
      End: tabs.length - 1,
    }[event.key];
    if (at < 0 || to === undefined) return;
    event.preventDefault();
    tabs[to]?.focus();
  }
  return (
    <div
      ref={list}
      role="tablist"
      aria-label="Observability views"
      onKeyDown={onKeyDown}
      className="flex overflow-x-auto border-b border-ink/15"
    >
      {TABS.map((tab) => (
        <button
          key={tab.id}
          type="button"
          role="tab"
          id={`observability-tab-${tab.id}`}
          aria-selected={tab.id === value}
          aria-controls={`observability-${tab.id}`}
          tabIndex={tab.id === value ? 0 : -1}
          onClick={() => onPick(tab.id)}
          className={cn(
            "min-h-11 shrink-0 border-b-3 px-3.5 font-semibold focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
            tab.id === value
              ? "border-teal text-ink"
              : "border-transparent text-ink/70 hover:text-ink",
          )}
        >
          {tab.label}
        </button>
      ))}
    </div>
  );
}

/**
 * Observability: a query builder that charts and lists the store's logs,
 * spans, metrics and custom data points; built-in dashboards of the
 * library's own metrics; one trace as a waterfall; and SQL of one's own.
 * Every view has an address. Only the operator, Owners and Administrators
 * reach it.
 *
 * @param props - Sign-out callback and navigation.
 */
export function ObservabilityPage({ onLogout, nav }: { onLogout: () => void; nav: AppNavProps }) {
  const [view, open] = useAddress();
  const range = timeRange(view.range);
  const names = useReadPluginNames();
  // A filter on a plugin finds nothing by its name before the names are read.
  const waits = names === null && view.builder.filters.some((filter) => filter.field === "plugin");
  const openTrace = (trace: string) => open({ tab: "trace", trace }, "push");
  const shared = (tab: ObservabilityTab) => ({
    active: view.tab === tab,
    range,
    onExpired: onLogout,
  });
  // Every tab stays while another shows, so it keeps what was typed and read.
  const panels: Record<ObservabilityTab, ReactNode> = {
    explore: (
      <ExploreTab
        {...shared("explore")}
        query={view.builder}
        onRun={(builder) => open({ builder }, "push")}
        onOpenTrace={openTrace}
      />
    ),
    dashboards: <DashboardsTab {...shared("dashboards")} />,
    trace: <TraceTab {...shared("trace")} traceId={view.trace} onOpen={openTrace} />,
    sql: (
      <SqlTab
        {...shared("sql")}
        sql={view.sql}
        suggestion={waits ? "" : listSql(view.builder, names ?? NO_PLUGIN_NAMES)}
        onRun={(sql) => open({ sql }, "push")}
        onOpenTrace={openTrace}
      />
    ),
  };
  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar
            nav={nav}
            onSignOut={async () => {
              await signOut();
              onLogout();
            }}
          />
        </div>
      </header>
      {/* Focusable, so the page scrolls from the keyboard when nothing in it takes focus. */}
      <div
        className="relative flex-1 overflow-y-auto px-3 py-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/40 sm:px-5"
        tabIndex={0}
      >
        <main className={cn("space-y-5 text-base/5.5", pageWidthClass)}>
          <PageHeading
            title="Observability"
            actions={
              <RangePicker value={view.range} onPick={(next) => open({ range: next }, "replace")} />
            }
          >
            <p className="max-w-[70ch] text-ink/70">
              The logs, traces and metrics this library&apos;s store keeps. Records can name people,
              books and paths, so only Administrators and the Owner see them.
            </p>
          </PageHeading>
          <Tabs value={view.tab} onPick={(tab) => open({ tab }, "push")} />
          <PluginNamesContext value={names}>
            {TABS.map(({ id }) => (
              <section
                key={id}
                id={`observability-${id}`}
                role="tabpanel"
                aria-labelledby={`observability-tab-${id}`}
                hidden={view.tab !== id}
                className="space-y-5"
              >
                {panels[id]}
              </section>
            ))}
          </PluginNamesContext>
        </main>
      </div>
    </div>
  );
}
