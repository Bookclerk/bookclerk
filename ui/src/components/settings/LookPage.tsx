import { useCallback, useState, type CSSProperties } from "react";
import { Note, PageMessages, SettingsTitle } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { useLoad } from "@/lib/hooks";
import { isApiError } from "@/lib/api";
import {
  chooseTheme,
  listThemes,
  refreshLibraryTheme,
  type AvailableTheme,
  type LibraryThemes,
  type ThemeDocument,
} from "@/lib/libraryTheme";

/** Corner radius of a preview's parts, in pixels. */
const PREVIEW_CORNERS: Record<ThemeDocument["corners"], number> = {
  square: 0,
  subtle: 3,
  rounded: 6,
  round: 9,
};

/** Font families as a CSS value; the server admits plain names only. */
function fontFamily(families: readonly string[]): string {
  return families.map((family) => (family.includes(" ") ? `"${family}"` : family)).join(", ");
}

/**
 * One appearance of a theme in small: a page with its bar, a card and a
 * button. It is a picture of colours, so assistive technology skips it.
 *
 * @param props - The theme's values, which appearance, and its logo.
 */
function ThemeSketch({
  theme,
  mode,
  logo,
}: {
  theme: ThemeDocument;
  mode: "light" | "dark";
  logo: string | null;
}) {
  const color = (role: string) => String(theme[mode][role]);
  const corner = PREVIEW_CORNERS[theme.corners];
  const page: CSSProperties = {
    backgroundColor: color("page"),
    color: color("text"),
    fontFamily: fontFamily(theme.typography.body),
  };
  return (
    <div className="flex min-w-0 flex-1 flex-col text-xs/4" style={page}>
      <div
        className="flex h-8 items-center gap-2 px-2.5"
        style={{ backgroundColor: color("bar"), borderBottom: `1px solid ${color("panel")}` }}
      >
        {logo && mode === "light" ? (
          <img src={logo} alt="" className="h-4 w-auto max-w-full object-contain" />
        ) : (
          <span style={{ color: color("attention") }}>●</span>
        )}
      </div>
      <div className="flex flex-col gap-1.5 p-2.5">
        <span
          className="text-base/5 font-bold"
          style={{ fontFamily: fontFamily(theme.typography.heading) }}
        >
          Library
        </span>
        <div
          className="flex flex-col gap-1 p-2"
          style={{ backgroundColor: color("card"), borderRadius: corner * 1.5 }}
        >
          <span>A good book</span>
          <span style={{ color: color("accentText") }}>12 hours left</span>
          <span
            className="self-start px-2 py-0.5 font-semibold"
            style={{
              backgroundColor: color("text"),
              color: color("page"),
              borderRadius: corner,
            }}
          >
            Listen
          </span>
        </div>
      </div>
    </div>
  );
}

/** What {@link LookCard} shows. */
interface LookCardProps {
  /** The look's name. */
  name: string;
  /** What it says about itself. */
  description: string | null;
  /** Its values, or `null` when it can't be used. */
  theme: ThemeDocument | null;
  /** Its logo, if it has one. */
  logo?: string | null;
  /** The library uses it now. */
  inUse: boolean;
  /** A line about its version or what is wrong with it. */
  detail?: string | null;
  /** The button's words. */
  action?: string;
  /** Something is being saved. */
  busy: boolean;
  /** Chooses it. */
  onUse: () => void;
}

/**
 * One look to choose, with a sketch of its light and dark appearance.
 *
 * @param props - See {@link LookCardProps}.
 */
function LookCard({
  name,
  description,
  theme,
  logo = null,
  inUse,
  detail,
  action = "Use this look",
  busy,
  onUse,
}: LookCardProps) {
  return (
    <li className="flex flex-col overflow-hidden rounded-xl bg-card shadow-sm ring-1 ring-ink/10">
      {theme ? (
        <div className="flex border-b border-ink/10" aria-hidden="true">
          <ThemeSketch theme={theme} mode="light" logo={logo} />
          <ThemeSketch theme={theme} mode="dark" logo={logo} />
        </div>
      ) : null}
      <div className="flex flex-1 flex-col gap-1 px-4 py-3.5">
        <h2 className="font-display text-xl font-semibold text-ink">{name}</h2>
        {description ? <p className="text-ink/70">{description}</p> : null}
        {detail ? <p className="text-ink/70">{detail}</p> : null}
        <div className="mt-auto pt-2">
          {inUse ? (
            <p className="flex min-h-10 items-center font-semibold text-teal-text">In use</p>
          ) : theme ? (
            <Button
              type="button"
              variant="secondary"
              disabled={busy}
              onClick={onUse}
              aria-label={`${action}: ${name}`}
            >
              {action}
            </Button>
          ) : null}
        </div>
      </div>
    </li>
  );
}

/** The line under a theme: what is wrong with it, or which version it is. */
function themeDetail(theme: AvailableTheme, chosen: LibraryThemes["selected"]): string {
  if (theme.problem) return `This theme can't be used. ${theme.problem}`;
  if (chosen?.key === theme.key && !theme.in_use) {
    return `Version ${theme.version}. The library uses it as it was in version ${chosen.version}.`;
  }
  return `Version ${theme.version}`;
}

/**
 * Settings, Look: the theme every patron's pages and Bookclerk's email wear.
 * A choice applies at once, on every open page.
 */
export function LookPage() {
  const [themes, setThemes] = useState<LibraryThemes | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      setThemes(await listThemes());
    } catch (err) {
      setError(isApiError(err) ? err.message : "The themes could not be read.");
    }
  }, []);
  useLoad(read);

  async function use(theme: AvailableTheme | null) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      setThemes(await chooseTheme(theme));
      await refreshLibraryTheme();
      setNotice(`The library now has the ${theme?.name ?? "classic"} look.`);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The look could not be saved.");
      await read();
    } finally {
      setBusy(false);
    }
  }

  const chosen = themes?.selected ?? null;
  const gone = chosen && !themes?.themes.some((theme) => theme.key === chosen.key);
  return (
    <>
      <SettingsTitle title="Look">
        The colors, fonts and logo of every patron&rsquo;s pages and of the email Bookclerk sends.
        Each patron still chooses light or dark for themselves.
      </SettingsTitle>
      <PageMessages error={error} notice={notice} />
      {chosen?.unavailable ? (
        <Note tone="warn">
          The theme this library chose can&rsquo;t be read, so everyone sees the classic look.
          Choose it again, or another one.
        </Note>
      ) : gone ? (
        <Note>
          This library uses {chosen.name} {chosen.version}. Its package is no longer here, and the
          look stays until you choose another.
        </Note>
      ) : null}
      {themes ? (
        <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,18rem),1fr))] gap-4">
          <LookCard
            name="Classic"
            description="Paper, ink and brick, the look Bookclerk comes with."
            theme={themes.classic}
            inUse={chosen === null}
            busy={busy}
            onUse={() => void use(null)}
          />
          {themes.themes.map((theme) => (
            <LookCard
              key={theme.key}
              name={theme.name}
              description={theme.description}
              theme={theme.document}
              logo={theme.logo}
              inUse={theme.in_use && !chosen?.unavailable}
              detail={themeDetail(theme, chosen)}
              action={chosen?.key === theme.key ? "Use this version" : undefined}
              busy={busy}
              onUse={() => void use(theme)}
            />
          ))}
        </ul>
      ) : null}
      <p className="max-w-[70ch] text-ink/70">
        More looks come as theme plugins. Once the operator has installed one, it shows here.
      </p>
    </>
  );
}
