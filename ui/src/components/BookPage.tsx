import { useEffect, useRef, type ReactNode } from "react";
import { ArrowLeft } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { BookChapters } from "@/components/BookChapters";
import { BookFacts } from "@/components/BookFacts";
import { useNameLinks, type MetaSearch } from "@/components/useNameLinks";
import { BookHero } from "@/components/BookHero";
import { BookRatings } from "@/components/BookRatings";
import { Folded } from "@/components/BookReviewCards";
import { BookSeries } from "@/components/BookSeries";
import { BookOffers, BookStoreButtons } from "@/components/BookStores";
import { BookTags } from "@/components/BookTags";
import { BookVersions } from "@/components/BookVersions";
import { ConvertBookPanel } from "@/components/ConvertBookPanel";
import { LibraryTagsEditor } from "@/components/LibraryTagsEditor";
import { PriceHistory } from "@/components/PriceHistory";
import { RealignChaptersPanel } from "@/components/RealignChaptersPanel";
import { StoredCopiesPanel } from "@/components/StoredCopiesPanel";
import { SimilarWorks } from "@/components/SimilarWorks";
import { TasteRadar } from "@/components/TasteRadar";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { Button } from "@/components/ui/button";
import { useBookListening } from "@/components/useBookListening";
import { useBookPage, type BookPageData } from "@/components/useBookPage";
import { useAudibleReviews, usePatronReviews, useSourceRatings } from "@/components/useBookRatings";
import { useOwnState } from "@/components/useOwnState";
import {
  signOut,
  storedEditions,
  type AuthRole,
  type EntityLink,
  type WorkDetail,
  type WorkEntities,
} from "@/lib/api";
import { storeLinksOf, storeOffers } from "@/lib/bookDetail";
import { titleFromExample, titleFromWork, useOpenBook } from "@/lib/bookNav";
import type { SourceRating } from "@/lib/bookPage";
import { combineRatings, ratersOf } from "@/lib/bookRatings";
import { seedOfPage, type BookRoute, type BookSeed } from "@/lib/bookRoute";
import { storeLabel } from "@/lib/catalogTitle";
import { bestOffer } from "@/lib/playerExtras";
import { playableEdition } from "@/lib/playTarget";
import { prepareDescriptionHtml } from "@/lib/safeHtml";
import { useServerCan } from "@/lib/serverCan";
import { storeBadgeSources } from "@/lib/storeBadges";
import type { TitleDetail } from "@/lib/titleDetail";
import { bookFormats, versionsOf, workIn } from "@/lib/versions";
import { pageHeaderClass, pageWidthClass, proseClass } from "@/lib/utils";

/** What the viewer may do with a book the library holds. */
export interface LibraryActions {
  /** Whether the viewer may queue acquires. */
  canAcquire: boolean;
  /** Whether the viewer has a library user to play as. */
  canListen: boolean;
}

/** Props of {@link BookPage}. */
export interface BookPageProps {
  /** Which book. */
  route: BookRoute;
  /** What the page it was opened from knew of it. */
  seed: BookSeed | null;
  /** The navigation over the page. */
  nav: AppNavProps;
  /** The viewer's role. */
  role?: AuthRole;
  /** What the viewer may do with a held book. */
  library: LibraryActions;
  /** Goes back to where the book was opened from. */
  onBack: () => void;
  /** Opens a search for a name or genre. */
  onSearch: MetaSearch;
  /** Called when the viewer signs out. */
  onLogout: () => void;
}

/** The ASIN Audible's reviews are read by. */
function audibleAsin(detail: TitleDetail | null): string {
  return (
    detail?.asin?.trim() ||
    detail?.store_editions?.find((e) => e.source.toLowerCase() === "audible")?.product_id.trim() ||
    ""
  );
}

/**
 * The ratings to combine: every site's answer, or while there is none, the
 * one the book's record came with. One that does not say how many people
 * gave it cannot be weighed, and is left out as the server leaves it out.
 */
function ratingsOf(detail: TitleDetail | null, read: SourceRating[] | null): SourceRating[] {
  if (read?.length) return read;
  if (detail?.rating_overall == null || !detail.rating_count) return [];
  return [
    {
      source: detail.source?.trim().toLowerCase() || "audible",
      overall: detail.rating_overall,
      performance: detail.rating_performance ?? undefined,
      story: detail.rating_story ?? undefined,
      rating_count: detail.rating_count,
      review_count: detail.review_count ?? undefined,
    },
  ];
}

/** The series a book is in, and its number there. */
function seriesOf(
  names: WorkEntities | null,
  detail: TitleDetail,
): { series: EntityLink; index: string | null } | null {
  const series = names?.series[0];
  if (!series) return null;
  const same = series.name.trim().toLowerCase() === detail.series?.trim().toLowerCase();
  return { series, index: (same && detail.series_index?.trim()) || null };
}

/** The tools of those who keep the library, folded until asked for. */
function LibrarianTools({ work, onChanged }: { work: WorkDetail; onChanged: () => void }) {
  const stored = storedEditions(work);
  return (
    <details className="rounded-xl bg-card p-4 shadow-sm ring-1 ring-ink/10">
      <summary className="cursor-pointer font-display text-lg font-semibold focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-teal">
        Look after this book
      </summary>
      <div className="mt-4 space-y-4">
        <LibraryTagsEditor workId={work.id} />
        {stored.length > 0 ? (
          <>
            <StoredCopiesPanel workId={work.id} />
            <ConvertBookPanel editions={stored} onQueued={onChanged} />
            <RealignChaptersPanel editions={stored} />
          </>
        ) : null}
      </div>
    </details>
  );
}

/** Everything on the page once the book is known. */
function BookBody({
  route,
  seed,
  data,
  detail,
  role,
  library,
  onSearch,
  back,
}: {
  data: BookPageData;
  detail: TitleDetail;
  back: ReactNode;
} & Pick<BookPageProps, "route" | "seed" | "role" | "library" | "onSearch">) {
  const openBook = useOpenBook();
  const serverCan = useServerCan();
  const { names, record, format } = data;
  // Everything but the librarian's tools is about the format shown.
  const work = data.work ? workIn(data.work, format) : null;
  const formats = record ? bookFormats(record) : [];
  const versions = record && format ? versionsOf(record, format) : [];
  const severalVersions = versions.length > 1 || (versions[0]?.editions.length ?? 0) > 1;
  const link = useNameLinks(names, data.namesBusy, onSearch);
  const state = useOwnState(work?.id ?? "", work?.state ?? null, data.setOwnState);
  const own = work && detail.can_edit_state ? state : null;
  const manifest = useBookListening(work, library.canListen);
  const sources = useSourceRatings(detail);
  const patrons = usePatronReviews(data.workId);
  const audible = useAudibleReviews(audibleAsin(detail));
  const raters = ratersOf(ratingsOf(detail, sources), patrons.read);
  const offers = storeOffers(detail, data.hints);
  const stores = storeBadgeSources({
    primary: detail.source,
    sources: detail.sources ?? [],
    editions: (detail.store_editions ?? []).map((e) => e.source),
    hints: detail.showCommerce ? offers.map((o) => o.source) : [],
    audible: Boolean(detail.asin?.trim()),
  });
  const links = [
    ...(work ? storeLinksOf(work) : []),
    ...offers.flatMap((o) => (o.url ? [{ source: o.source.toLowerCase(), url: o.url }] : [])),
  ];
  const description = detail.description ? prepareDescriptionHtml(detail.description) : "";
  const series = seriesOf(names, detail);
  const keeper = role === "operator" || role === "owner" || role === "administrator";
  const postStore = detail.sources?.length === 1 ? storeLabel(detail.sources[0]!) : null;

  return (
    <>
      <BookHero
        route={route}
        seed={seedOfPage(seed, data.title, format)}
        detail={detail}
        work={work}
        formats={formats}
        format={format}
        onFormat={data.setFormat}
        versions={versions.length}
        {...link}
        rating={combineRatings(raters)}
        ratingsRead={sources !== null && (patrons.read !== null || !data.workId)}
        own={own}
        manifest={manifest}
        playable={Boolean(library.canListen && serverCan.play && work && playableEdition(work))}
        sampleOffer={
          data.recordingHeld || detail.library_edition_id
            ? undefined
            : {
                price: bestOffer(data.hints),
                wished: Boolean(detail.wishlist_uuid),
                wish: detail.wishlist_uuid ? null : data.sendWish,
              }
        }
        onAcquire={
          library.canAcquire && serverCan.acquire && work ? () => void data.acquire() : undefined
        }
        onAddFree={
          // Acquire downloads a recording the library already lists.
          serverCan.acquire && data.freeEdition && !(data.formatHeld && library.canAcquire)
            ? () => void data.addFree()
            : undefined
        }
        freeHeld={data.formatHeld}
        onWish={data.recordingHeld || detail.wishlist_uuid ? undefined : () => void data.wish()}
        onUnwish={detail.wishlist_uuid ? () => void data.unwish() : undefined}
        busy={data.busy}
        problem={data.problem ?? own?.failed ?? null}
        onProblem={data.setProblem}
        back={back}
      />
      <div className="space-y-10 px-4 pb-12 pt-2 sm:px-5 lg:px-8">
        <div className="grid grid-cols-[minmax(0,1fr)] gap-x-12 gap-y-10 lg:grid-cols-[minmax(0,1fr)_23rem] lg:grid-rows-[auto_auto_1fr] xl:grid-cols-[minmax(0,1fr)_26rem] min-[125rem]:grid-cols-[minmax(0,5fr)_minmax(0,6fr)_30rem] min-[125rem]:grid-rows-[auto_1fr]">
          <div className="space-y-7 empty:hidden">
            {description ? (
              <section className="space-y-3" aria-labelledby="book-about">
                <h2 id="book-about" className="font-display text-2xl font-semibold">
                  About this book
                </h2>
                <Folded clamp="line-clamp-10" content={description} className="leading-relaxed">
                  {/* Safe: prepareDescriptionHtml escapes text and emits only allowlisted tags. */}
                  <div className={proseClass} dangerouslySetInnerHTML={{ __html: description }} />
                </Folded>
              </section>
            ) : null}
            {severalVersions && format ? (
              <BookVersions
                versions={versions}
                format={format}
                work={work}
                canPlay={library.canListen && serverCan.play}
                onAcquire={
                  library.canAcquire && serverCan.acquire
                    ? (editions) => void data.acquire(editions)
                    : undefined
                }
                busy={data.busy}
                onProblem={data.setProblem}
              />
            ) : null}
            <BookStoreButtons
              // A store with a line under "Where to get it" is not named twice.
              stores={
                detail.showCommerce
                  ? stores.filter((s) => !offers.some((o) => o.source.toLowerCase() === s))
                  : stores
              }
              links={links}
            />
            {series ? <BookSeries {...series} coverPath={detail.cover_path ?? null} /> : null}
          </div>
          <div className="space-y-9 empty:hidden lg:col-start-2 lg:row-span-3 lg:row-start-1 min-[125rem]:col-start-3 min-[125rem]:row-span-2">
            {detail.showCommerce ? <BookOffers offers={offers} busy={data.hintsBusy} /> : null}
            <PriceHistory query={data.pricedQuery} />
            <TasteRadar
              workId={work?.id}
              knownWorkId={data.workId}
              title={detail.title}
              authors={detail.authors}
              series={detail.series}
              genres={detail.categories}
              description={detail.description}
              onOpenWork={(near) =>
                openBook({ work: near.work_id }, { title: titleFromExample(near) })
              }
            />
            {own ? <BookTags own={own} /> : null}
            {manifest ? <BookChapters manifest={manifest} /> : null}
          </div>
          <div className="space-y-7">
            <section className="space-y-3" aria-labelledby="book-details">
              <h2 id="book-details" className="font-display text-2xl font-semibold">
                Details
              </h2>
              <BookFacts detail={detail} {...link} onSearch={onSearch} />
            </section>
            {keeper && data.work ? (
              <LibrarianTools work={data.work} onChanged={() => void data.reload()} />
            ) : null}
          </div>
          <div className="empty:hidden min-[125rem]:col-start-2 min-[125rem]:row-span-2 min-[125rem]:row-start-1">
            <BookRatings
              raters={raters}
              patrons={patrons}
              audible={audible}
              own={own}
              store={postStore}
            />
          </div>
        </div>
        {work ? (
          <SimilarWorks
            workId={work.id}
            onOpen={(other) => openBook({ work: other.id }, { title: titleFromWork(other) })}
          />
        ) : null}
      </div>
    </>
  );
}

/**
 * A book's own page, for a book the library holds and one a store sells
 * alike: what it is, playing or getting it, how it fits the patron's taste,
 * and what everyone thinks of it. Give it a `key` of its address.
 *
 * @param props - See {@link BookPageProps}.
 */
export function BookPage(props: BookPageProps) {
  const { route, seed, nav, onBack, onLogout } = props;
  const data = useBookPage(route, seed);
  const { state, detail } = data;
  const main = useRef<HTMLElement | null>(null);
  // Opened from another page: the keyboard and a screen reader start here,
  // not on the button left behind.
  useEffect(() => {
    main.current?.focus({ preventScroll: true });
  }, []);
  const back = (
    <Button variant="secondary" className="min-h-10 bg-card px-3" onClick={onBack}>
      <ArrowLeft className="h-4 w-4" aria-hidden />
      Back
    </Button>
  );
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
      {/* Positioned, so text only a screen reader gets scrolls with the page
          instead of making the window itself scroll into nothing. */}
      <div className="relative min-h-0 flex-1 overflow-auto">
        <main
          ref={main}
          tabIndex={-1}
          aria-label={detail?.title ?? "Book"}
          className="w-full outline-none"
        >
          {detail && state === "ready" ? (
            <BookBody {...props} data={data} detail={detail} back={back} />
          ) : (
            <div className="space-y-6 px-4 py-4 sm:px-5 lg:px-8">
              {back}
              {state === "loading" ? (
                <div className="flex justify-center py-16" role="status">
                  <WaveformThrobber size="sm" />
                  <span className="sr-only">Loading…</span>
                </div>
              ) : (
                <div className="space-y-3 py-8" role="alert">
                  <h1 className="font-display text-2xl font-semibold">
                    {state === "failed" ? "Couldn't load this book" : "No such book"}
                  </h1>
                  <p className="text-ink/80">
                    {state === "failed"
                      ? "The library did not answer."
                      : "Neither the library nor its stores know a book at this address."}
                  </p>
                  {state === "failed" ? (
                    <Button variant="secondary" onClick={() => void data.reload()}>
                      Try again
                    </Button>
                  ) : null}
                </div>
              )}
            </div>
          )}
        </main>
      </div>
    </div>
  );
}
