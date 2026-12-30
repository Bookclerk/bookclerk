import { useContext, useEffect, useId, useState } from "react";
import { Check, CircleMinus, Pencil, RotateCcw, Undo2, X } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { PageHeading } from "@/components/PageHeading";
import { PreferencesContext } from "@/components/preferencesContext";
import { StoreTasteShelf } from "@/components/StoreTasteShelf";
import { TasteChart } from "@/components/TasteChart";
import { useTasteChartState } from "@/components/tasteChartState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  fetchMyTaste,
  resetTasteChoices,
  setTasteExclusion,
  setTasteLibraryPrior,
  signOut,
  updateTasteAxis,
  type MyTaste,
  type MyTasteAxis,
  type TasteChart as TasteChartKind,
  type TasteEvidence,
  type TasteImportance,
  type TasteWork,
} from "@/lib/api";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";

/** Most characters a patron's name for an axis may have (the daemon's limit). */
const NAME_CHARS = 60;

/** What each kind of evidence is called on a work. */
const EVIDENCE_LABEL: Record<TasteEvidence, string> = {
  finished: "Finished",
  rated: "Rated",
  listened: "Listened",
  held: "In your library",
  wished: "Wished for",
  visited: "Opened",
  household: "On the library's shelves",
};

/** The importance choices, in the order they are offered. */
const IMPORTANCE: { value: TasteImportance; label: string }[] = [
  { value: "less", label: "Less" },
  { value: "usual", label: "Usual" },
  { value: "more", label: "More" },
];

/**
 * Why there is no taste to show, in words.
 *
 * @param state - The page's state, when it is not `ready`.
 * @returns A sentence for the patron.
 */
/** A group of interests as the page lists it. */
interface ShownGroup {
  /** The group's id. */
  id: string;
  /** Its heading; absent when every group is one interest, so the page lists them flat. */
  title?: string;
  /** Its interests, heaviest first. */
  axes: MyTasteAxis[];
}

/**
 * The viewer's interests under the broad groups the taste radar draws, or one
 * list without headings when no group joins more than one interest.
 */
function shownGroups(taste: MyTaste): ShownGroup[] {
  const byId = new Map(taste.axes.map((axis) => [axis.id, axis]));
  const groups = taste.groups ?? [];
  const joined = groups.some((group) => group.axes.length > 1);
  if (!joined) {
    return [{ id: "all", axes: taste.axes }];
  }
  const listed = new Set<string>();
  const shown: ShownGroup[] = groups.map((group) => {
    const axes = group.axes
      .map((id) => byId.get(id))
      .filter((axis): axis is MyTasteAxis => axis !== undefined);
    axes.forEach((axis) => listed.add(axis.id));
    return { id: group.id, title: group.name, axes };
  });
  const rest = taste.axes.filter((axis) => !listed.has(axis.id));
  if (rest.length > 0) {
    shown.push({ id: "rest", title: "Other interests", axes: rest });
  }
  return shown.filter((group) => group.axes.length > 0);
}

function emptyMessage(state: MyTaste["state"]): string {
  switch (state) {
    case "no_model":
      return "Your taste is worked out with the library's embedding model, and none is running yet.";
    case "embedding":
      return "The library is still being read. Your taste shows up here once it is done.";
    case "rebuilding":
      return "Your taste is being worked out again. Check back in a minute.";
    case "no_taste":
      return "Finish, rate or wish for a few books and your taste shows up here.";
    case "ready":
      return "";
  }
}

/**
 * Says in words how far an axis can be trusted as a lasting interest,
 * from its confidence (0.5 for two equal books, 0.8 for eight).
 */
function settled(confidence: number): string {
  if (confidence >= 0.75) return "A settled interest.";
  if (confidence >= 0.5) return "Taking shape.";
  return "Too few books to be sure yet.";
}

/** Who an axis's books belong to, as the start of a sentence. */
function madeOf(axis: MyTasteAxis): string {
  const count = axis.books === 1 ? "1 book" : `${axis.books} books`;
  if (axis.provenance === "library") return `From ${count} on the library's shelves`;
  if (axis.provenance === "mixed") return `From ${count} and wishes, yours and the library's`;
  return axis.books === 1 ? "From 1 of your books or wishes" : `From ${count} and wishes of yours`;
}

/**
 * My Taste: the parts of a patron's taste Discover ranks their shelves by,
 * the books behind each, and what the patron can change about them:
 * rename a part, say how much it counts, leave a book out, keep the
 * library's shelves from standing in, or forget every choice.
 *
 * @param props - Logout handler and nav props.
 */
export function TastePage({ onLogout, nav }: { onLogout: () => void; nav: AppNavProps }) {
  const [taste, setTaste] = useState<MyTaste | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  // The chart is shared with Preferences, where it can also be changed;
  // outside the app's provider (a story) the page keeps its own.
  const sharedChart = useContext(PreferencesContext)?.tasteChart;
  const ownChart = useTasteChartState();
  const charts = sharedChart ?? ownChart;
  const chart = charts.chart;
  const savingChart = charts.saving;
  const loadChart = charts.load;
  useEffect(() => {
    loadChart();
  }, [loadChart]);

  /** Shows `next` at once and saves it as the viewer's chart. */
  async function chooseChart(next: TasteChartKind) {
    setError(null);
    try {
      await charts.choose(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save the chart");
    }
  }

  useEffect(() => {
    let current = true;
    fetchMyTaste()
      .then((read) => {
        if (current) setTaste(read);
      })
      .catch((err: unknown) => {
        if (current) setError(err instanceof Error ? err.message : "Could not load your taste");
      });
    return () => {
      current = false;
    };
  }, []);

  /** Runs one change, showing the taste it answers with. */
  async function change(run: () => Promise<MyTaste>): Promise<boolean> {
    setBusy(true);
    setError(null);
    try {
      setTaste(await run());
      return true;
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save the change");
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  const ready = taste?.state === "ready";

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      <div className="flex-1 overflow-y-auto px-3 py-5 sm:px-5">
        <main className={cn("space-y-6", pageWidthClass)}>
          <PageHeading
            title="My taste"
            id="taste-heading"
            actions={
              taste && !confirmReset ? (
                <Button variant="ghost" disabled={busy} onClick={() => setConfirmReset(true)}>
                  <RotateCcw className="h-4 w-4" aria-hidden />
                  Reset my choices
                </Button>
              ) : null
            }
          >
            <p className="max-w-3xl text-sm text-ink/70">
              Discover groups the books you finish, rate and wish for by what they are about. Each
              group is a part of your taste, and your shelves are ranked by how well a book fits one
              of them.
            </p>
          </PageHeading>

          {confirmReset ? (
            <section
              className="space-y-3 rounded-xl bg-card px-4 py-3 ring-1 ring-ink/10"
              aria-labelledby="taste-reset-heading"
            >
              <h2 id="taste-reset-heading" className="font-semibold text-ink">
                Start over?
              </h2>
              <p className="text-sm text-ink/70">
                Forget every name, weight and left-out book, and let the library's books fill in
                again.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button
                  variant="danger"
                  disabled={busy}
                  autoFocus
                  onClick={() => {
                    setConfirmReset(false);
                    void change(resetTasteChoices);
                  }}
                >
                  Forget my choices
                </Button>
                <Button variant="ghost" onClick={() => setConfirmReset(false)}>
                  Keep them
                </Button>
              </div>
            </section>
          ) : null}

          {error ? (
            <p
              className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
              role="alert"
            >
              {error}
            </p>
          ) : null}

          {taste && !taste.up_to_date ? (
            <p className="rounded-md bg-card-mid px-3 py-2 text-sm text-ink ring-1 ring-ink/5">
              Your taste is being worked out again with your changes. The parts below may still show
              the books you left out until it is done.
            </p>
          ) : null}

          <div className="grid items-start gap-x-12 gap-y-8 lg:grid-rows-[auto_1fr] lg:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)] 2xl:grid-cols-[minmax(0,1fr)_minmax(0,1.6fr)]">
            <div className="min-w-0 space-y-6">
              <section className="space-y-3" aria-labelledby="taste-chart-heading">
                <h2
                  id="taste-chart-heading"
                  className="font-display text-xl font-semibold text-ink"
                >
                  What you listen to
                </h2>
                {!taste ? (
                  <p className="text-sm text-ink/70">{error ? "" : "Loading…"}</p>
                ) : !ready ? (
                  <p className="text-sm text-ink/70">{emptyMessage(taste.state)}</p>
                ) : (
                  <TasteChart
                    taste={taste}
                    chart={chart}
                    busy={savingChart}
                    onChart={(next) => void chooseChart(next)}
                  />
                )}
              </section>
            </div>
            <div className="min-w-0 space-y-6 lg:row-span-2">
              {ready ? (
                <section className="space-y-3" aria-labelledby="taste-parts-heading">
                  <h2
                    id="taste-parts-heading"
                    className="font-display text-xl font-semibold text-ink"
                  >
                    How much each part counts
                  </h2>
                  <ul className="space-y-5">
                    {shownGroups(taste).map((group) => (
                      <li key={group.id} className="space-y-2">
                        {group.title ? (
                          <h3 className="font-display text-lg font-semibold text-ink">
                            {group.title}
                          </h3>
                        ) : null}
                        <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(30rem,100%),1fr))] gap-x-10">
                          {group.axes.map((axis) => (
                            <li key={axis.id}>
                              <AxisCard
                                axis={axis}
                                busy={busy}
                                onRename={(name) =>
                                  change(() => updateTasteAxis(axis.id, { name }))
                                }
                                onImportance={(importance) =>
                                  void change(() => updateTasteAxis(axis.id, { importance }))
                                }
                                onLeaveOut={(work) =>
                                  void change(() => setTasteExclusion(work.work_id, true))
                                }
                              />
                            </li>
                          ))}
                        </ul>
                      </li>
                    ))}
                  </ul>
                  {taste.unplaced > 0 ? (
                    <p className="text-sm text-ink/70">
                      {taste.unplaced === 1
                        ? "1 more of your books does not lean any way yet, so it is in no part."
                        : `${taste.unplaced} more of your books do not lean any way yet, so they are in no part.`}
                    </p>
                  ) : null}
                </section>
              ) : null}
              {taste && taste.excluded.length > 0 ? (
                <section className="space-y-2" aria-labelledby="taste-excluded-heading">
                  <h2
                    id="taste-excluded-heading"
                    className="font-display text-lg font-semibold text-ink"
                  >
                    Left out
                  </h2>
                  <p className="text-sm text-ink/70">
                    These books are not used to work out your taste.
                  </p>
                  <ul className="divide-y divide-ink/10 rounded-md bg-card ring-1 ring-ink/10">
                    {taste.excluded.map((work) => (
                      <li
                        key={work.work_id}
                        className="flex items-center justify-between gap-3 px-3 py-2"
                      >
                        <span className="min-w-0 truncate text-sm text-ink">{work.title}</span>
                        <Button
                          variant="ghost"
                          className="h-8 shrink-0 px-2"
                          disabled={busy}
                          onClick={() => void change(() => setTasteExclusion(work.work_id, false))}
                        >
                          <Undo2 className="h-4 w-4" aria-hidden />
                          Take back
                        </Button>
                      </li>
                    ))}
                  </ul>
                </section>
              ) : null}
            </div>
            <div className="min-w-0 space-y-6">
              {taste ? (
                <section className="space-y-2" aria-labelledby="taste-library-heading">
                  <h2
                    id="taste-library-heading"
                    className="font-display text-lg font-semibold text-ink"
                  >
                    The library's shelves
                  </h2>
                  <label className="flex items-start gap-2 text-sm text-ink">
                    <input
                      type="checkbox"
                      className="mt-0.5 h-4 w-4 accent-teal"
                      checked={taste.library_prior === "on"}
                      disabled={busy}
                      onChange={(e) =>
                        void change(() => setTasteLibraryPrior(e.target.checked ? "on" : "off"))
                      }
                    />
                    <span>
                      Let the library's books fill in while I have few of my own
                      <span className="block text-ink/70">
                        They count for less than yours, and stop once you have a few books of your
                        own.
                        {taste.uses_library
                          ? " Some of the parts here come from them right now."
                          : taste.library_prior === "on"
                            ? " None of the parts here come from them right now, so this changes nothing yet: your taste is built from your own books and wishes."
                            : " None of the parts here come from them right now: your taste is built from your own books and wishes."}
                      </span>
                    </span>
                  </label>
                </section>
              ) : null}
              <section className="space-y-2" aria-labelledby="taste-how-heading">
                <h2 id="taste-how-heading" className="font-display text-lg font-semibold text-ink">
                  How it is used
                </h2>
                <ul className="list-disc space-y-1 pl-5 text-sm text-ink/70">
                  <li>
                    Books you finish or rate and books you wish for count most; books from the
                    library's shelves count least. Not finishing a book is not taken as a dislike.
                  </li>
                  <li>
                    A book's page shows how much of it falls in each part. A small shape means
                    little in common was found, not that you would dislike it.
                  </li>
                  <li>
                    A new name is yours only and shows at once. How much a part counts reaches your
                    shelves when they are next ranked.
                  </li>
                  <li>Leaving a book out works your taste out again without it.</li>
                </ul>
              </section>
            </div>
          </div>
          {ready ? <StoreTasteShelf /> : null}
        </main>
      </div>
    </div>
  );
}

/** Props of {@link AxisCard}. */
export interface AxisCardProps {
  /** The part of the taste shown. */
  axis: MyTasteAxis;
  /** True while a change is being saved. */
  busy: boolean;
  /** Saves a new name, or `null` for the original; resolves `true` when saved. */
  onRename: (name: string | null) => Promise<boolean>;
  /** Saves how much the part counts. */
  onImportance: (importance: TasteImportance) => void;
  /** Leaves one of its books out of the taste. */
  onLeaveOut: (work: TasteWork) => void;
}

/**
 * One part of a patron's taste: its name (which they can change), how
 * much it weighs on their shelves, how much they want it to count, and
 * the books behind it.
 */
export function AxisCard({ axis, busy, onRename, onImportance, onLeaveOut }: AxisCardProps) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(axis.name);
  const importanceId = useId();
  const share = Math.round(Math.min(Math.max(axis.share, 0), 1) * 100);

  async function save() {
    const name = draft.trim();
    if (await onRename(name === axis.profile_name ? null : name)) setEditing(false);
  }

  return (
    <article className="h-full space-y-2.5 border-t border-ink/10 py-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        {editing ? (
          <form
            className="flex min-w-0 flex-1 items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              void save();
            }}
          >
            <Input
              value={draft}
              maxLength={NAME_CHARS}
              aria-label="Name of this part of your taste"
              autoFocus
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setEditing(false);
              }}
              className="h-9"
            />
            <Button
              type="submit"
              variant="primary"
              className="h-9 px-2"
              disabled={busy || !draft.trim()}
            >
              <Check className="h-4 w-4" aria-hidden />
              Save
            </Button>
            <Button
              type="button"
              variant="ghost"
              className="h-9 px-2"
              onClick={() => setEditing(false)}
            >
              <X className="h-4 w-4" aria-hidden />
              <span className="sr-only">Cancel</span>
            </Button>
          </form>
        ) : (
          <div className="min-w-0">
            <h4 className="flex items-center gap-2 font-semibold text-ink">
              {axis.name}
              {axis.new ? (
                <span title="All of its books are among your newest">
                  <Badge className="bg-teal/15 text-ink normal-case tracking-normal">New</Badge>
                </span>
              ) : null}
            </h4>
            {axis.renamed ? (
              <p className="text-xs text-ink/70">Discover calls it “{axis.profile_name}”</p>
            ) : null}
          </div>
        )}
        {editing ? null : (
          <div className="flex shrink-0 gap-1">
            <Button
              variant="ghost"
              className="h-8 px-2"
              disabled={busy}
              onClick={() => {
                setDraft(axis.name);
                setEditing(true);
              }}
            >
              <Pencil className="h-4 w-4" aria-hidden />
              Rename
            </Button>
            {axis.renamed ? (
              <Button
                variant="ghost"
                className="h-8 px-2"
                disabled={busy}
                onClick={() => void onRename(null)}
              >
                <Undo2 className="h-4 w-4" aria-hidden />
                Original name
              </Button>
            ) : null}
          </div>
        )}
      </div>

      <div className="grid gap-3 sm:grid-cols-2">
        <div className="space-y-1">
          <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">
            Weight on your shelves
          </p>
          <div
            className="h-1.5 rounded-full bg-ink/10"
            role="meter"
            aria-label="Weight on your shelves"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={share}
          >
            <div className="h-full rounded-full bg-teal" style={{ width: `${share}%` }} />
          </div>
          <p className="text-xs text-ink/70">
            {madeOf(axis)}. {settled(axis.confidence)}
          </p>
        </div>
        <fieldset className="space-y-1">
          <legend
            id={importanceId}
            className="text-xs font-semibold uppercase tracking-wide text-ink/70"
          >
            How much it counts
          </legend>
          <div
            className="inline-flex rounded-md bg-ink/5 p-0.5"
            role="radiogroup"
            aria-labelledby={importanceId}
          >
            {IMPORTANCE.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={axis.importance === option.value}
                disabled={busy}
                onClick={() => {
                  if (axis.importance !== option.value) onImportance(option.value);
                }}
                className={cn(
                  "rounded-sm px-3 py-1 text-sm transition-colors",
                  axis.importance === option.value
                    ? "bg-card font-semibold text-ink shadow-sm"
                    : "text-ink/70 hover:text-ink",
                )}
              >
                {option.label}
              </button>
            ))}
          </div>
        </fieldset>
      </div>

      {axis.works.length > 0 ? (
        <details>
          <summary className="cursor-pointer text-sm text-ink/70 hover:text-ink">
            The books behind it<span className="sr-only">: {axis.name}</span>
          </summary>
          <ul className="mt-1 divide-y divide-ink/10">
            {axis.works.map((work) => (
              <li key={work.work_id} className="flex items-center justify-between gap-3 py-1.5">
                <div className="min-w-0">
                  <p className="truncate text-sm text-ink">{work.title}</p>
                  <p className="truncate text-xs text-ink/70">
                    {work.evidence.map((kind) => EVIDENCE_LABEL[kind]).join(" · ")}
                  </p>
                </div>
                <Button
                  variant="ghost"
                  className="h-8 shrink-0 px-2"
                  disabled={busy}
                  onClick={() => onLeaveOut(work)}
                  aria-label={`Leave out ${work.title}`}
                >
                  <CircleMinus className="h-4 w-4" aria-hidden />
                  Leave out
                </Button>
              </li>
            ))}
          </ul>
          {axis.books > axis.works.length ? (
            <p className="text-xs text-ink/70">{axis.books - axis.works.length} more not listed</p>
          ) : null}
        </details>
      ) : null}
    </article>
  );
}
