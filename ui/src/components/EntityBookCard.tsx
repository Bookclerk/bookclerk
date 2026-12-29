import { useMemo, useState, type ReactNode, type Ref } from "react";
import { Bookmark, Headphones, Loader2, Pause, Play } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { FormatMarks } from "@/components/FormatTabs";
import { TasteMatch } from "@/components/TasteMatch";
import { useReached, useTitlePrices } from "@/components/titlePrices";
import type { Recommendation, TitleMetaQuery, WorkListening, WorkSummary } from "@/lib/api";
import type { BookRoute, BookSeed } from "@/lib/bookRoute";
import { catalogTitleFromRec, type CatalogTitle } from "@/lib/catalogTitle";
import { storeNote } from "@/lib/entityText";
import { findSample, sampleSourceKey, storeSampleFallback } from "@/lib/sample";
import { useSampleState, webSamplePlayer } from "@/lib/webPlayer";
import { cn } from "@/lib/utils";

/** The round buttons at a card's end. */
const iconButtonClass =
  "flex h-11 w-11 items-center justify-center rounded-full text-ink hover:bg-ink/5 focus-visible:outline-2 focus-visible:outline-teal disabled:cursor-default disabled:opacity-60";

/**
 * One book on a series or person page: its cover, place and what
 * it costs or that the library has it, with how well it matches the
 * viewer's taste until they start it. Pressing it opens the details; the
 * buttons beside it show where the card has room, and the details offer the
 * same.
 *
 * @param props - What the card says, `onOpen`, and its buttons as `children`.
 */
export function EntityBookCard({
  title,
  coverPath,
  eyebrow,
  note,
  forms,
  marks,
  match,
  listening,
  onOpen,
  children,
  ref,
}: {
  title: string;
  coverPath?: string | null;
  eyebrow?: string | null;
  note: string;
  /** The narrations, translations and other forms the card stands for. */
  forms?: string | null;
  /** The formats to mark, on a page that lists more than one. */
  marks?: Pick<WorkSummary, "formats" | "held_formats"> | null;
  match?: number | null;
  listening?: WorkListening;
  onOpen: () => void;
  children?: ReactNode;
  /** The card's list item, to watch when it comes near the screen. */
  ref?: Ref<HTMLLIElement>;
}) {
  return (
    <li ref={ref} className="@container flex min-w-0 overflow-hidden rounded-xl bg-card shadow-sm">
      <button
        type="button"
        onClick={onOpen}
        className="group flex min-w-0 flex-1 items-center gap-4 text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal"
      >
        <CoverThumb
          path={coverPath}
          className="min-h-24 w-24 self-stretch rounded-none bg-fold shadow-none @[26rem]:min-h-29 @[26rem]:w-29"
        />
        <span className="flex min-w-0 flex-1 flex-col gap-1 py-3 pr-4">
          {eyebrow ? (
            <span className="truncate text-sm font-semibold text-teal-text">{eyebrow}</span>
          ) : null}
          <span className="line-clamp-2 font-display text-lg leading-snug font-semibold text-ink group-hover:underline">
            {title}
          </span>
          <span className="flex flex-wrap gap-x-2.5 text-sm text-ink/70">
            {note}
            <TasteMatch match={match} progress={listening} />
          </span>
          {forms ? <span className="text-sm text-ink/70">{forms}</span> : null}
          {marks ? <FormatMarks work={marks} className="mt-0.5" /> : null}
        </span>
      </button>
      {children ? (
        <span className="hidden shrink-0 items-center gap-1 pr-3 @[26rem]:flex">{children}</span>
      ) : null}
    </li>
  );
}

/**
 * A book the library lacks, on a series or person page. It shows
 * the cheapest price the page came with, and asks every store once it comes
 * near the screen, so a store the library's own records do not know of can
 * name a lower one.
 *
 * @param props - The stores' book, whether the patron wishes for it, what
 *   {@link EntityBookCard} says, `onOpen`, which gets the book with the
 *   prices found, and its buttons as `children`.
 */
export function StoreBookCard({
  card,
  wished,
  eyebrow,
  forms,
  marks,
  onOpen,
  children,
}: {
  card: Recommendation;
  wished: boolean;
  eyebrow: string | null;
  forms: string | null;
  marks: Pick<WorkSummary, "formats" | "held_formats"> | null;
  onOpen: (title: CatalogTitle) => void;
  children: ReactNode;
}) {
  const [ref, near] = useReached<HTMLLIElement>();
  const query = useMemo(
    () => ({
      title: card.title,
      authors: card.authors,
      asin: card.asin,
      isbn: card.isbn,
      candidate_source: card.candidate_source,
      candidate_product_id: card.candidate_product_id,
      store_editions: card.store_editions,
    }),
    [card],
  );
  const { hints, best } = useTitlePrices(query, card.purchase_hints, near);
  return (
    <EntityBookCard
      ref={ref}
      title={card.title}
      coverPath={card.cover_path}
      eyebrow={eyebrow}
      note={storeNote(card, best, wished)}
      forms={forms}
      marks={marks}
      match={card.taste_match}
      onOpen={() => onOpen(catalogTitleFromRec({ ...card, purchase_hints: hints }, null))}
    >
      {children}
    </EntityBookCard>
  );
}

/** Plays a held book in the player bar. */
export function PlayIconButton({ title, onPlay }: { title: string; onPlay: () => void }) {
  return (
    <button
      type="button"
      onClick={onPlay}
      title="Play"
      aria-label={`Play ${title}`}
      className={iconButtonClass}
    >
      <Play className="h-5 w-5 fill-current" aria-hidden />
    </button>
  );
}

/** Adds a store's book to the patron's wishlist, or says it is there. */
export function WishIconButton({
  title,
  wished,
  busy,
  onWish,
}: {
  title: string;
  wished: boolean;
  busy: boolean;
  onWish: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onWish}
      disabled={busy || wished}
      title={wished ? "On your wishlist" : "Add to wishlist"}
      aria-label={wished ? `${title} is on your wishlist` : `Add ${title} to your wishlist`}
      className={iconButtonClass}
    >
      <Bookmark className={cn("h-5 w-5", wished && "fill-current")} aria-hidden />
    </button>
  );
}

/**
 * Plays a store's sample of a book in the player bar. A store is asked for
 * it only when this is pressed, as a page lists many books.
 *
 * @param props - The book as title-meta sees it, who reads it, its page
 *   and what that page starts from, its cover, and `onNote`, told why nothing plays.
 */
export function SampleIconButton({
  query,
  narrators,
  book,
  seed,
  coverPath,
  onNote,
}: {
  query: TitleMetaQuery;
  narrators?: string | null;
  book: BookRoute | null;
  seed?: BookSeed;
  coverPath?: string | null;
  onNote: (note: string) => void;
}) {
  const [looking, setLooking] = useState(false);
  // Names the recording, not the work: a series lists a work's recordings
  // under different tabs, each with a sample of its own.
  const sampleKey = `entity-page|${query.title}|${sampleSourceKey(null, query)}`;
  const state = useSampleState();
  const mine = state.target?.key === sampleKey;
  const playing = mine && state.status === "playing";
  const waiting = looking || (mine && state.status === "loading");

  /** Pauses or resumes this book's sample, or finds and starts it. */
  async function press() {
    const player = webSamplePlayer();
    if (mine) {
      player.toggle();
      return;
    }
    setLooking(true);
    try {
      const sample = await findSample(null, query);
      if (!sample) {
        onNote(`No store has a sample of ${query.title}.`);
        return;
      }
      player.play({
        key: sampleKey,
        title: query.title,
        authors: query.authors?.trim() || null,
        narrators: narrators?.trim() || null,
        book,
        seed,
        coverPath: coverPath ?? null,
        sample,
        fallback: () => storeSampleFallback(query),
      });
    } catch {
      onNote(`Couldn't look for a sample of ${query.title}.`);
    } finally {
      setLooking(false);
    }
  }

  return (
    <button
      type="button"
      onClick={() => void press()}
      disabled={waiting}
      title="Sample"
      aria-label={`${playing ? "Pause" : "Play"} the sample of ${query.title}`}
      className={iconButtonClass}
    >
      {waiting ? (
        <Loader2 className="h-5 w-5 animate-spin" aria-hidden />
      ) : playing ? (
        <Pause className="h-5 w-5" aria-hidden />
      ) : (
        <Headphones className="h-5 w-5" aria-hidden />
      )}
    </button>
  );
}
