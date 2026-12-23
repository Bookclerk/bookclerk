import { useState, type ReactNode } from "react";
import { Bell, BellOff, Bookmark, Check, ExternalLink, Plus } from "lucide-react";
import { CoverFan } from "@/components/CoverFan";
import { EntityLinkButton } from "@/components/EntityLinkButton";
import { LongText, PersonBiography, PersonPortrait } from "@/components/PersonAbout";
import { StoreLogo } from "@/components/StoreLogo";
import { TasteMatch } from "@/components/TasteMatch";
import { Button } from "@/components/ui/button";
import {
  setFollow,
  wishForSeries,
  type EntityKind,
  type EntityLink,
  type EntityStoreText,
  type Follow,
  type PersonPage,
  type SeriesPage,
  type SharedLabel,
} from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { labelValue, type LabelChoice } from "@/lib/entityAddress";
import { ENTITY_NOUN, missingLine } from "@/lib/entityText";
import { cn } from "@/lib/utils";

/**
 * Runs a follow or wish change, then reads the page again: the request to
 * send, what to say when it fails, and what to say when it succeeds.
 */
export type ChangeFollow = <T>(
  change: () => Promise<T>,
  failed: string,
  confirm?: (result: T) => string | null,
) => Promise<void>;

/** The page's kind over its name. */
function Heading({ kind, name }: { kind: EntityKind; name: string }) {
  return (
    <div>
      <p className="text-sm font-semibold text-ink/70">{ENTITY_NOUN[kind]}</p>
      <h1 className="font-display text-4xl leading-tight font-bold text-balance text-ink lg:text-5xl short:text-3xl">
        {name}
      </h1>
    </div>
  );
}

/** How many linked names a line shows before the reader asks for the rest. */
const NAMES_SHOWN = 6;

/** A name a line links, with what is said after it. */
interface LinkedName extends EntityLink {
  /** A few words after the name, such as "2 of 3". */
  note?: string;
}

/** One line of linked names, such as who reads an author's books. */
function NameLine({
  label,
  kind,
  names,
}: {
  label: string;
  kind: EntityKind;
  names: readonly LinkedName[];
}) {
  const [all, setAll] = useState(false);
  if (names.length === 0) return null;
  const shown = all ? names : names.slice(0, NAMES_SHOWN);
  return (
    <p className="text-lg leading-8">
      <span className="text-ink/70">{label} </span>
      {shown.map((entity, i) => (
        <span key={entity.id}>
          {i > 0 ? <span className="text-ink/70">, </span> : null}
          <EntityLinkButton route={{ kind, id: entity.id }}>{entity.name}</EntityLinkButton>
          {entity.note ? <span className="text-base text-ink/70"> ({entity.note})</span> : null}
        </span>
      ))}
      {names.length > shown.length ? (
        <>
          {" "}
          <button
            type="button"
            onClick={() => setAll(true)}
            className="font-semibold text-teal-text hover:underline"
          >
            and {names.length - shown.length} more
          </button>
        </>
      ) : null}
    </p>
  );
}

/** The store's own page about the series or person, and whether more is coming. */
function StorePage({ store }: { store: EntityStoreText }) {
  if (!store.page_url && !store.filling) return null;
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
      {store.page_url ? (
        <a
          href={store.page_url}
          target="_blank"
          rel="noopener noreferrer"
          className="inline-flex min-h-11 items-center gap-2 rounded-xl border border-ink/20 bg-card py-1 pr-3.5 pl-2 font-semibold text-ink hover:border-ink/40 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
        >
          {store.source ? <StoreLogo source={store.source} className="h-7 w-7" /> : null}
          {store.source ? storeLabel(store.source) : "At the store"}
          <ExternalLink className="h-4 w-4 text-ink/70" aria-hidden />
          <span className="sr-only">(opens the store)</span>
        </a>
      ) : null}
      {store.filling ? (
        <p className="text-sm text-ink/70" role="status">
          Looking up the rest at the stores…
        </p>
      ) : null}
    </div>
  );
}

/**
 * The genres and themes the page's books share, as buttons that keep the
 * books below to one of them.
 */
export function SharedLabels({
  genres,
  themes,
  chosen,
  onChoose,
}: {
  genres: readonly SharedLabel[];
  themes: readonly SharedLabel[];
  chosen?: LabelChoice;
  onChoose: (choice?: LabelChoice) => void;
}) {
  const groups = [
    { kind: "genre", name: "Genres", labels: genres, look: "bg-teal/15" },
    { kind: "theme", name: "Themes", labels: themes, look: "" },
  ] as const;
  return groups.map(({ kind, name, labels, look }) =>
    labels.length === 0 ? null : (
      <div key={kind} role="group" aria-label={name} className="flex flex-wrap items-center gap-2">
        <span className="min-w-15 text-ink/70">{name}</span>
        {labels.map((label) => {
          const value = labelValue(label);
          const on = chosen?.kind === kind && chosen.value === value;
          return (
            <button
              key={value}
              type="button"
              aria-pressed={on}
              onClick={() => onChoose(on ? undefined : { kind, value })}
              className={cn(
                "min-h-11 rounded-full border px-3.5 font-medium focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal",
                on
                  ? "border-ink bg-ink text-paper"
                  : cn("border-ink/20 text-ink hover:border-ink/40", look),
              )}
            >
              {label.label}
            </button>
          );
        })}
      </div>
    ),
  );
}

/**
 * Follow, unfollow and the new-title notification switch for a page.
 *
 * @param props - The follow as the page read it, whether a change is under
 *   way, and the handlers.
 */
export function FollowControls({
  follow,
  busy,
  onFollow,
  onUnfollow,
  onNotify,
}: {
  follow?: Follow;
  busy: boolean;
  onFollow: () => void;
  onUnfollow: () => void;
  onNotify: (notify: boolean) => void;
}) {
  if (!follow) {
    return (
      <Button className="min-h-11 px-4" disabled={busy} onClick={onFollow}>
        <Plus className="h-4 w-4" aria-hidden />
        Follow
      </Button>
    );
  }
  return (
    <>
      <Button
        className="min-h-11 px-4"
        disabled={busy}
        onClick={onUnfollow}
        aria-label="Following; select to stop following"
      >
        <Check className="h-4 w-4" aria-hidden />
        Following
      </Button>
      <Button
        variant="secondary"
        className="min-h-11 px-4"
        disabled={busy}
        onClick={() => onNotify(!follow.notify)}
        title={follow.notify ? "Select to stop notifications" : "Select to be notified"}
      >
        {follow.notify ? (
          <Bell className="h-4 w-4" aria-hidden />
        ) : (
          <BellOff className="h-4 w-4" aria-hidden />
        )}
        {follow.notify ? "Telling you about new books" : "Not telling you about new books"}
      </Button>
    </>
  );
}

/**
 * The top of a series page: its covers, name, people, how much of it the
 * library has and what to do about that.
 *
 * @param props - The page as read; `wishedNow` are works wished for since;
 *   `busy` while a change runs; `onChange` runs one; `controls` are the
 *   follow buttons and `labels` the genres and themes.
 */
export function SeriesHead({
  series,
  wishedNow,
  busy,
  onChange,
  controls,
  labels,
}: {
  series: SeriesPage;
  wishedNow: ReadonlySet<string>;
  busy: boolean;
  onChange: ChangeFollow;
  controls: ReactNode;
  labels: ReactNode;
}) {
  const shown = series.tracks.find((t) => t.key === series.track);
  // A series already wished for in this track still offers the entries
  // shown without a wish: a wish for the series stopped part way, or
  // past its first 100 entries, or the listener dropped some and wants
  // them back.
  const wishing = series.follow?.wish_track === series.track;
  const lacking = series.entries.filter((e) => e.card);
  const unwished = lacking.filter((e) => !e.wished && !wishedNow.has(e.work_id)).length;
  // The store's count is for the series as a whole, so it only stands in
  // for the total when the series has a single recording.
  const total =
    series.tracks.length > 1
      ? (shown?.entries ?? series.entries.length)
      : Math.max(series.store.book_count ?? 0, series.entries.length);
  const covers = series.entries.flatMap((e) => e.held?.cover_path ?? e.card?.cover_path ?? []);
  const fan = covers.length > 0 ? covers : series.store.image_path ? [series.store.image_path] : [];
  return (
    <div className="flex min-w-0 flex-col gap-x-8 gap-y-4 sm:flex-row-reverse sm:items-start sm:justify-between min-[152rem]:flex-col min-[152rem]:justify-start">
      {fan.length > 0 ? (
        <CoverFan
          paths={fan}
          className="w-80 max-w-full self-center sm:w-[36vw] sm:max-w-[32.5rem] sm:self-start short:w-[32vw]"
        />
      ) : null}
      <div className="flex min-w-0 flex-1 flex-col gap-4">
        <Heading kind="series" name={series.name} />
        <div className="-mt-2 flex flex-wrap gap-x-6">
          <NameLine label="By" kind="authors" names={series.authors} />
          <NameLine label="Read by" kind="narrators" names={series.narrators} />
        </div>
        <p className="text-lg text-ink/75">
          {series.held} of {total} in your library.
          {series.missing ? ` ${missingLine(series.missing)}` : null}
        </p>
        <TasteMatch match={series.taste_match} words of="books" className="-mt-2 text-lg" />
        <div className="flex flex-wrap items-center gap-2.5">
          {controls}
          {series.track && lacking.length > 0 ? (
            <Button
              variant="secondary"
              className="min-h-11 px-4"
              disabled={busy || unwished === 0}
              onClick={() =>
                void onChange(
                  () => wishForSeries(series.id, series.track),
                  "Couldn't wish for this series.",
                  ({ wished }) => {
                    const count = wished === 1 ? "1 book" : `${wished} books`;
                    return `Wished for ${count}. New ones will be wished for too.`;
                  },
                )
              }
            >
              <Bookmark className="h-4 w-4" aria-hidden />
              {unwished === 0
                ? "All on your wishlist"
                : series.held > 0 || unwished < lacking.length
                  ? "Wishlist the rest"
                  : "Wishlist the series"}
            </Button>
          ) : null}
          {/* Starting to wish also wishes for what is missing now, so
              while some is, only the button above, which says so, does. */}
          {series.track && (wishing || unwished === 0) ? (
            <label className="flex min-h-11 items-center gap-2.5">
              <input
                type="checkbox"
                className="h-5 w-5 accent-teal"
                checked={wishing}
                disabled={busy}
                onChange={() =>
                  void onChange(
                    () =>
                      setFollow("series", series.id, {
                        notify: series.follow?.notify,
                        wish_track: wishing ? undefined : series.track,
                      }),
                    "Couldn't change what is wished for.",
                  )
                }
              />
              Also wish for new books in the series
            </label>
          ) : null}
        </div>
        {series.store.description ? <LongText text={series.store.description} /> : null}
        {labels}
        <StorePage store={series.store} />
      </div>
    </div>
  );
}

/**
 * The top of an author's or narrator's page: their picture, name, series,
 * who they work with and biography.
 *
 * @param props - The kind and page as read; `onChanged` reads it again
 *   after a biography changes; `controls` are the follow buttons and
 *   `labels` the genres and themes.
 */
export function PersonHead({
  kind,
  person,
  onChanged,
  controls,
  labels,
}: {
  kind: "authors" | "narrators";
  person: PersonPage;
  onChanged: () => Promise<void>;
  controls: ReactNode;
  labels: ReactNode;
}) {
  const { about } = person;
  return (
    <div className="flex min-w-0 flex-col gap-4 sm:flex-row sm:items-start sm:gap-10 short:gap-6">
      <PersonPortrait
        name={person.name}
        path={about.picture?.image_path}
        className="h-30 w-30 rounded-[2.5rem] shadow-md sm:h-57 sm:w-48 sm:rounded-2xl lg:h-72 lg:w-60 min-[152rem]:h-90 min-[152rem]:w-75 short:h-39 short:w-33"
      />
      <div className="flex min-w-0 flex-1 flex-col gap-4">
        <Heading kind={kind} name={person.name} />
        <div className="-mt-2 flex flex-wrap gap-x-6">
          <NameLine
            label="Series"
            kind="series"
            names={person.series.map((s) => ({ ...s, note: `${s.held} of ${s.books} here` }))}
          />
          <NameLine
            label={kind === "authors" ? "Read by" : "Reads"}
            kind={kind === "authors" ? "narrators" : "authors"}
            names={person.collaborators.map((p) => ({
              ...p,
              note: p.works > 1 ? `${p.works} books` : undefined,
            }))}
          />
        </div>
        <p className="text-lg text-ink/75">
          {person.held.length} in your library
          {person.others.length > 0 ? `, ${person.others.length} more at the stores` : null}.
        </p>
        <TasteMatch match={person.taste_match} words of="books" className="-mt-2 text-lg" />
        <div className="flex flex-wrap items-center gap-2.5">{controls}</div>
        <PersonBiography
          personId={person.id}
          name={person.name}
          about={about}
          onChanged={onChanged}
        />
        {labels}
        <StorePage store={person.store} />
      </div>
    </div>
  );
}
