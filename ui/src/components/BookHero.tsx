import { useId, useState, type ReactNode } from "react";
import { Bookmark, Check, Download, Library, Pause, Play, Plus } from "lucide-react";
import { BookCover } from "@/components/BookCover";
import { NameList } from "@/components/BookFacts";
import type { NameLinks } from "@/components/useNameLinks";
import { BookShelfPanel } from "@/components/BookShelfPanel";
import { BranchRequestButtons } from "@/components/BranchRequestButtons";
import { FormatIcon } from "@/components/FormatTabs";
import { CoverBackdrop } from "@/components/CoverBackdrop";
import { PlayNextButton } from "@/components/PlayNextButton";
import { SampleButton } from "@/components/SampleButton";
import { StarRating } from "@/components/StarRating";
import { WisherAvatars } from "@/components/WisherAvatars";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import type { OwnState } from "@/components/useOwnState";
import type { AcquireStatus, WorkDetail, WorkFormat } from "@/lib/api";
import { canAcquireMore, detailIdentityKey, displayReasons } from "@/lib/bookDetail";
import { countsLine, type CombinedRating } from "@/lib/bookRatings";
import type { BookRoute, BookSeed } from "@/lib/bookRoute";
import { splitMetaList } from "@/lib/catalogTitle";
import { formatName, isAudioFormat } from "@/lib/formats";
import { formatDuration } from "@/lib/libraryFilters";
import { SHELVES } from "@/lib/ownShelf";
import { inAppClick } from "@/lib/links";
import type { PlaybackManifest } from "@/lib/playback";
import { formatRemaining } from "@/lib/playerTimeline";
import type { SampleOffer } from "@/lib/samplePlayer";
import type { TitleDetail } from "@/lib/titleDetail";
import { cn } from "@/lib/utils";
import type { BookFormat } from "@/lib/versions";
import { playWork, usePlayerState, webPlayer } from "@/lib/webPlayer";

/** How each acquire state looks and reads. */
const STATUS: Record<AcquireStatus, readonly [string, string]> = {
  acquired: ["Acquired", "bg-teal/15 text-teal-text"],
  not_acquired: ["Not acquired", "bg-ink/10 text-ink/80"],
  queued: ["Queued", "bg-parchment text-ink"],
  downloading: ["Downloading", "bg-teal/25 text-ink"],
  error: ["Failed", "bg-brick/15 text-brick-text"],
};

/** How far the patron is in the book: a bar and the time left. */
function Progress({ manifest }: { manifest: PlaybackManifest }) {
  const player = usePlayerState();
  const live = player.target?.editionId === manifest.edition_id;
  const position = live ? player.positionMs : (manifest.progress?.position_ms ?? 0);
  const length =
    (live ? player.durationMs : null) ?? manifest.duration_ms ?? manifest.progress?.duration_ms;
  const done = !live && manifest.progress?.is_finished;
  if (!length || position <= 0 || done) return null;
  const percent = Math.min(100, Math.round((position / length) * 100));
  return (
    <div className="flex max-w-md items-center gap-3 text-sm">
      <div
        role="progressbar"
        aria-label="How far you are"
        aria-valuenow={percent}
        aria-valuemin={0}
        aria-valuemax={100}
        className="h-1.5 flex-1 overflow-hidden rounded-full bg-ink/15"
      >
        <div className="h-full rounded-full bg-teal" style={{ width: `${percent}%` }} />
      </div>
      <span className="tabular-nums">{formatRemaining(length - position, 1)} left</span>
    </div>
  );
}

/** Plays the held book, pauses it, or goes on from where the patron was. */
function PlayButton({
  work,
  manifest,
  onProblem,
}: {
  work: WorkDetail;
  manifest: PlaybackManifest | null;
  onProblem: (problem: string | null) => void;
}) {
  const player = usePlayerState();
  const mine = player.target?.workId === work.id;
  const playing = mine && (player.status === "playing" || player.status === "loading");
  const place = manifest?.progress;
  // A book that failed to play before it began has not been started.
  const started =
    (mine && (player.status !== "error" || player.positionMs > 0)) ||
    (place != null && place.position_ms > 0 && !place.is_finished);
  return (
    <Button
      className="min-h-11 min-w-36 px-5"
      onClick={() => {
        onProblem(null);
        if (mine && player.status !== "error") {
          webPlayer().toggle();
          return;
        }
        void playWork(work.id, work)
          .then(onProblem)
          .catch((err: unknown) =>
            onProblem(err instanceof Error ? err.message : "Could not play this book"),
          );
      }}
    >
      {playing ? (
        <Pause className="h-4 w-4 fill-current" aria-hidden />
      ) : (
        <Play className="h-4 w-4 fill-current" aria-hidden />
      )}
      {playing ? "Pause" : started ? "Continue" : "Play"}
    </Button>
  );
}

/** Goes to a section of the page; the address keeps naming the book alone. */
function goTo(id: string) {
  return inAppClick(() => {
    const section = document.getElementById(id);
    section?.scrollIntoView({ block: "start" });
    section?.focus({ preventScroll: true });
  });
}

/** Picks which of the book's formats the page is about. */
function FormatSwitch({
  formats,
  format,
  onFormat,
}: Pick<BookHeroProps, "formats" | "format" | "onFormat">) {
  return (
    <div role="group" aria-label="Format" className="flex flex-wrap gap-2">
      {formats.map((f) => (
        <button
          key={f.format}
          type="button"
          aria-pressed={f.format === format}
          onClick={() => onFormat(f.format)}
          className={cn(
            "flex min-h-12 items-center gap-2.5 rounded-lg border px-3 py-1.5 text-left transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal",
            f.format === format
              ? "border-teal bg-card-strong ring-1 ring-teal"
              : "border-ink/20 bg-card/70 hover:border-ink/40",
          )}
        >
          <FormatIcon format={f.format} className="h-5 w-5" />
          <span className="leading-tight">
            <span className="block font-semibold">{formatName(f.format)}</span>
            <span className="block text-sm text-ink/75">
              {[
                f.minutes ? formatDuration(f.minutes) : null,
                f.held ? "In the library" : "Not in the library",
              ]
                .filter(Boolean)
                .join(" · ")}
            </span>
          </span>
        </button>
      ))}
    </div>
  );
}

/** Props of {@link BookHero}. */
export interface BookHeroProps extends NameLinks {
  /** The page it heads. */
  route: BookRoute;
  /** What a link back to the page passes on, once anything is known of the book. */
  seed: BookSeed | undefined;
  /** The book. */
  detail: TitleDetail;
  /** The library's record in the format shown, when it holds the book. */
  work: WorkDetail | null;
  /** The formats the book comes in; one, or none known, has no switch. */
  formats: readonly BookFormat[];
  /** The format shown. */
  format: WorkFormat | null;
  /** Shows another format. */
  onFormat: (format: WorkFormat) => void;
  /** How many versions there are in the format shown. */
  versions: number;
  /** The score of everyone together. */
  rating: CombinedRating;
  /** Whether the stores have answered, so no score means there is none. */
  ratingsRead: boolean;
  /** The patron's own state, when they can keep one. */
  own: OwnState | null;
  /** What the patron can listen to. */
  manifest: PlaybackManifest | null;
  /** Whether Play is offered. */
  playable: boolean;
  /** What the full player says the book can be had for, when it is not held. */
  sampleOffer?: SampleOffer;
  /** Queues what is left to acquire, when the viewer may. */
  onAcquire?: () => void;
  /** Adds a free edition of the book, when a store gives one away. */
  onAddFree?: () => void;
  /** Whether the library lists that edition already, without a copy of it. */
  freeHeld?: boolean;
  /** Wishes for the book, when it can be wished for. */
  onWish?: () => void;
  /** Takes the wish back, when there is one. */
  onUnwish?: () => void;
  /** Whether one of those is being saved. */
  busy: boolean;
  /** What went wrong. */
  problem: string | null;
  /** Shows or clears a problem. */
  onProblem: (problem: string | null) => void;
  /** The Back button. */
  back: ReactNode;
}

/**
 * The top of a book's page: the cover over a wash of its own colours, what
 * the book is, who wrote and reads it, and what can be done with it.
 *
 * @param props - See {@link BookHeroProps}.
 */
export function BookHero(props: BookHeroProps) {
  const { detail, work, rating, own, manifest, busy, problem, onProblem } = props;
  const [shelfOpen, setShelfOpen] = useState(false);
  const shelfId = useId();
  const link = { names: props.names, pressed: props.pressed, onPress: props.onPress };
  const by = splitMetaList(detail.authors).length > 0;
  const read = splitMetaList(detail.narrators).length > 0;
  const status = detail.acquire_status ? STATUS[detail.acquire_status] : null;
  const published = detail.published_at ? new Date(detail.published_at) : null;
  const facts = [
    detail.length_minutes ? formatDuration(detail.length_minutes) : null,
    published && !Number.isNaN(published.getTime()) ? String(published.getUTCFullYear()) : null,
    detail.is_abridged == null ? null : detail.is_abridged ? "Abridged" : "Unabridged",
  ].filter(Boolean);
  const wishers = detail.wishers ?? [];
  const wishCount = detail.wish_count ?? wishers.length;
  const reason = displayReasons(detail.reasons)[0];
  const shelf = SHELVES.find(([id]) => id === own?.stored.reading_status)?.[1];
  const counts = countsLine(rating);
  return (
    <section className="relative overflow-hidden" aria-labelledby="book-title">
      <CoverBackdrop
        path={detail.cover_path}
        className="opacity-30 max-md:portrait:opacity-100 xl:opacity-60 2xl:opacity-80"
      />
      <div className="relative space-y-4 px-4 pb-8 pt-4 sm:px-5 lg:px-8">
        {props.back}
        <div className="grid grid-cols-[clamp(11rem,26vw,25rem)_minmax(0,1fr)] items-start gap-x-8 gap-y-5 max-md:portrait:grid-cols-1 max-md:portrait:justify-items-center lg:items-center lg:gap-x-10">
          <BookCover detail={detail} className="shadow-xl max-md:portrait:w-[min(62vw,16rem)]" />
          <div className="w-full min-w-0 max-w-2xl space-y-3.5">
            <div className="space-y-1.5">
              <h1
                id="book-title"
                className="text-balance break-words font-display text-3xl font-bold leading-[1.1] tracking-tight lg:text-4xl xl:text-5xl"
              >
                {detail.title}
              </h1>
              {detail.subtitle ? (
                <p className="text-lg leading-snug text-ink/80">{detail.subtitle}</p>
              ) : null}
            </div>
            {by || read ? (
              <p className="flex flex-wrap gap-x-5 gap-y-1 text-lg leading-snug">
                {by ? (
                  <span>
                    By <NameList raw={detail.authors} kind="authors" {...link} />
                  </span>
                ) : null}
                {read ? (
                  <span>
                    Read by <NameList raw={detail.narrators} kind="narrators" {...link} />
                  </span>
                ) : null}
              </p>
            ) : null}
            {props.formats.length > 1 ? (
              <FormatSwitch
                formats={props.formats}
                format={props.format}
                onFormat={props.onFormat}
              />
            ) : null}
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2 text-ink/80">
              {facts.length > 0 ? <span>{facts.join(" · ")}</span> : null}
              {props.versions > 1 ? (
                <a
                  href="#versions"
                  onClick={goTo("versions")}
                  className="rounded-sm font-semibold text-teal-text hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
                >
                  See all {props.versions} versions
                </a>
              ) : null}
              {status ? <Badge className={status[1]}>{status[0]}</Badge> : null}
              {detail.no_longer_included ? (
                <Badge className="bg-ink/8 text-ink/80">No longer included</Badge>
              ) : null}
              {detail.wishlist_uuid ? (
                <Badge className="bg-teal/15 text-teal-text">On your wishlist</Badge>
              ) : null}
            </div>
            {/* The line keeps its place while the scores are read, so they never
                push the buttons below from under a press. */}
            {rating.overall !== null ? (
              <a
                href="#ratings"
                onClick={goTo("ratings")}
                className="flex w-fit max-w-full items-center gap-x-2.5 rounded-md hover:underline focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-teal"
              >
                <StarRating value={rating.overall} starClassName="h-5 w-5" />
                <span className="font-semibold tabular-nums">{rating.overall.toFixed(1)}</span>
                {counts ? <span className="min-w-0 truncate text-ink/80">{counts}</span> : null}
              </a>
            ) : (
              <p className="min-h-6 text-ink/70">{props.ratingsRead ? "No ratings yet" : null}</p>
            )}
            {wishers.length > 0 ? (
              <div className="flex flex-wrap items-center gap-2.5 text-ink/80">
                <WisherAvatars
                  wishers={wishers}
                  wishCount={detail.wish_count}
                  max={8}
                  avatarClassName="h-7 w-7 text-[0.7rem]"
                />
                <span>
                  On the wishlist of {wishCount} {wishCount === 1 ? "person" : "people"}
                </span>
              </div>
            ) : null}
            {reason ? <p className="text-ink/80">{reason}</p> : null}
            <div className="flex flex-wrap items-center gap-2.5 pt-1">
              {props.playable && work ? (
                <>
                  <PlayButton work={work} manifest={manifest} onProblem={onProblem} />
                  <PlayNextButton workId={work.id} title={detail.title} />
                </>
              ) : null}
              {props.onAcquire && canAcquireMore(detail) ? (
                <Button
                  className="min-h-11 px-5"
                  onClick={props.onAcquire}
                  disabled={busy || detail.acquire_status === "downloading"}
                >
                  <Download className="h-4 w-4" aria-hidden />
                  Acquire
                </Button>
              ) : null}
              {props.onAddFree ? (
                <Button className="min-h-11 px-5" disabled={busy} onClick={props.onAddFree}>
                  {props.freeHeld ? (
                    <Download className="h-4 w-4" aria-hidden />
                  ) : (
                    <Plus className="h-4 w-4" aria-hidden />
                  )}
                  {props.freeHeld ? "Download" : "Add to library"}
                </Button>
              ) : null}
              {props.onWish ? (
                <Button
                  variant={props.onAddFree ? "secondary" : undefined}
                  className="min-h-11 px-5"
                  disabled={busy}
                  onClick={props.onWish}
                >
                  <Bookmark className="h-4 w-4" aria-hidden />
                  Wishlist
                </Button>
              ) : null}
              {props.onUnwish ? (
                <Button
                  variant="secondary"
                  className="min-h-11"
                  disabled={busy}
                  onClick={props.onUnwish}
                >
                  <Bookmark className="h-4 w-4 fill-current" aria-hidden />
                  Remove from wishlist
                </Button>
              ) : null}
              {own ? (
                <>
                  <Button
                    variant="secondary"
                    className="min-h-11"
                    disabled={own.saving}
                    aria-pressed={own.stored.is_finished}
                    onClick={() => void own.save({ is_finished: !own.stored.is_finished })}
                  >
                    <Check className="h-4 w-4" aria-hidden />
                    {own.stored.is_finished ? "Finished" : "Mark finished"}
                  </Button>
                  <Button
                    variant="secondary"
                    className="min-h-11"
                    aria-expanded={shelfOpen}
                    aria-controls={shelfOpen ? shelfId : undefined}
                    onClick={() => setShelfOpen((v) => !v)}
                  >
                    <Library className="h-4 w-4" aria-hidden />
                    {shelf ? `On your shelf: ${shelf}` : "Add to shelf"}
                  </Button>
                </>
              ) : null}
              {/* Last, since it only shows once a sample was found. */}
              {props.format === null || isAudioFormat(props.format) ? (
                <SampleButton
                  sampleKey={detailIdentityKey(detail)}
                  editionId={detail.library_edition_id}
                  query={{
                    title: detail.title,
                    authors: detail.authors,
                    asin: detail.asin,
                    isbn: detail.isbn,
                    store_editions: detail.store_editions ?? [],
                  }}
                  narrators={detail.narrators}
                  book={props.route}
                  seed={props.seed}
                  coverPath={detail.cover_path}
                  offer={props.sampleOffer}
                />
              ) : null}
            </div>
            {manifest ? <Progress manifest={manifest} /> : null}
            {own && shelfOpen ? <BookShelfPanel id={shelfId} own={own} /> : null}
            <BranchRequestButtons through={detail.available_through} />
            {detail.error_message ? (
              <p className="rounded-md bg-brick/10 px-3 py-2 text-sm text-brick-text">
                {detail.error_message}
              </p>
            ) : null}
            {problem ? (
              <p role="alert" className="text-sm font-medium text-brick-text">
                {problem}
              </p>
            ) : null}
          </div>
        </div>
      </div>
    </section>
  );
}
