import { Search } from "lucide-react";
import { useId, useState, type ReactNode } from "react";
import { LinkRow } from "@/components/settings/rows";
import { CLOCK_MS, useNow } from "@/components/settings/useNow";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { inAppClick } from "@/lib/links";
import {
  findSettings,
  minutesUntil,
  pathForSettings,
  settingsPageInfo,
  visibleSettingsGroups,
  type SettingsAccess,
  type SettingsPageId,
} from "@/lib/settingsPages";
import { cn } from "@/lib/utils";

/** What the navigation shows, beside the page or as a phone's list. */
export interface SettingsNavProps {
  /** The page on show. */
  current: SettingsPageId;
  /** What the session may reach. */
  access: SettingsAccess;
  /** The pages with something that needs the reader. */
  waiting: ReadonlySet<SettingsPageId>;
  /** Set while an Owner has operator access: when it ends, if known. */
  elevation: { until: string | null } | null;
  /** Ends operator access. */
  onEndElevation: () => void;
  /** Opens a page, and a row on it when a search result names one. */
  onOpen: (page: SettingsPageId, row?: string) => void;
}

/** The mark of a page with something that needs the reader. */
function WaitingDot() {
  return (
    <>
      <span className="h-2 w-2 shrink-0 rounded-full bg-brick" aria-hidden="true" />
      <span className="sr-only">Needs you</span>
    </>
  );
}

/**
 * How long operator access lasts, with a button that ends it.
 *
 * @param props - When it ends, and what the button does.
 */
function ElevationBox({ until, onEnd }: { until: string | null; onEnd: () => void }) {
  const minutes = minutesUntil(until, useNow(CLOCK_MS));
  return (
    <section
      aria-label="Operator access"
      className="flex flex-col items-start gap-0.5 border-t border-ink/10 px-2.5 pt-3.5 text-base/5.5 text-ink"
    >
      <p className="font-semibold">Operator access is on</p>
      {minutes === null ? null : (
        <p className="text-ink/70">
          Ends in {minutes} {minutes === 1 ? "minute" : "minutes"}
        </p>
      )}
      <Button type="button" variant="secondary" className="mt-1.5" onClick={onEnd}>
        End now
      </Button>
    </section>
  );
}

/**
 * The search box with what it found.
 *
 * @param props - The navigation's own, with the words typed and
 *   `children`, which show while nothing is typed.
 */
function FindSetting({
  access,
  onOpen,
  children,
}: Pick<SettingsNavProps, "access" | "onOpen"> & { children: ReactNode }) {
  const [query, setQuery] = useState("");
  const found = findSettings(query, access);
  const typed = query.trim() !== "";
  return (
    <>
      <search className="relative block">
        <Search
          className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-ink/70"
          aria-hidden
        />
        <Input
          type="search"
          aria-label="Find a setting"
          placeholder="Find a setting"
          className="min-h-10 pl-9 text-base"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      </search>
      <p className="sr-only" role="status">
        {typed ? `${found.length} ${found.length === 1 ? "setting" : "settings"} found` : ""}
      </p>
      {typed && found.length === 0 ? (
        <p className="px-2.5 text-ink/70">No setting has that name.</p>
      ) : null}
      {typed ? (
        <ul>
          {found.map((setting) => (
            <li key={`${setting.page} ${setting.label}`}>
              <a
                href={pathForSettings({ page: setting.page })}
                onClick={inAppClick(() => {
                  setQuery("");
                  onOpen(setting.page, setting.row);
                })}
                className="flex min-h-12 flex-col justify-center rounded-lg px-2.5 py-1.5 text-base/5 hover:bg-ink/5 focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-teal"
              >
                <span className="font-semibold text-ink">{setting.label}</span>
                <span className="text-ink/70">{settingsPageInfo(setting.page).label}</span>
              </a>
            </li>
          ))}
        </ul>
      ) : (
        children
      )}
    </>
  );
}

/**
 * The navigation beside a Settings page, from a tablet's width up.
 *
 * @param props - See {@link SettingsNavProps}.
 */
export function SettingsNav({
  current,
  access,
  waiting,
  elevation,
  onEndElevation,
  onOpen,
}: SettingsNavProps) {
  const id = useId();
  return (
    <nav aria-label="Settings" className="flex flex-col gap-4">
      <FindSetting access={access} onOpen={onOpen}>
        {visibleSettingsGroups(access).map((group) => (
          <div key={group.label}>
            <h2
              id={`${id}-${group.label}`}
              className="px-2.5 pb-1 text-[0.9375rem]/5 font-normal text-ink/70"
            >
              {group.label}
            </h2>
            <ul aria-labelledby={`${id}-${group.label}`}>
              {group.pages.map((page) => (
                <li key={page.id}>
                  <a
                    href={pathForSettings({ page: page.id })}
                    aria-current={page.id === current ? "page" : undefined}
                    onClick={inAppClick(() => onOpen(page.id))}
                    className={cn(
                      "flex min-h-9.5 items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-base/5 text-ink hover:bg-ink/5 focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-teal",
                      page.id === current && "bg-ink/5 font-semibold",
                    )}
                  >
                    {page.label}
                    {waiting.has(page.id) ? <WaitingDot /> : null}
                  </a>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </FindSetting>
      {elevation ? <ElevationBox until={elevation.until} onEnd={onEndElevation} /> : null}
    </nav>
  );
}

/**
 * The list of Settings pages a phone opens on, in place of the navigation.
 *
 * @param props - See {@link SettingsNavProps}.
 */
export function SettingsIndex({
  access,
  waiting,
  elevation,
  onEndElevation,
  onOpen,
}: Omit<SettingsNavProps, "current">) {
  const id = useId();
  return (
    <nav aria-labelledby={`${id}-title`} className="flex flex-col gap-5">
      <h1 id={`${id}-title`} className="font-display text-[1.625rem]/8.5 font-bold text-ink">
        Settings
      </h1>
      {elevation ? <ElevationBox until={elevation.until} onEnd={onEndElevation} /> : null}
      <FindSetting access={access} onOpen={onOpen}>
        {visibleSettingsGroups(access).map((group) => (
          <section key={group.label} className="space-y-2">
            <h2 className="font-display text-xl font-semibold text-ink">{group.label}</h2>
            <div className="divide-y divide-ink/10 rounded-xl bg-card px-3.5 shadow-sm ring-1 ring-ink/5">
              {group.pages.map((page) => (
                <LinkRow
                  key={page.id}
                  href={pathForSettings({ page: page.id })}
                  onOpen={() => onOpen(page.id)}
                >
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="font-semibold text-ink">{page.label}</span>
                    <span className="text-ink/70">{page.summary}</span>
                  </span>
                  {waiting.has(page.id) ? <WaitingDot /> : null}
                </LinkRow>
              ))}
            </div>
          </section>
        ))}
      </FindSetting>
    </nav>
  );
}
