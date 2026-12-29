import { useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CoverThumb } from "@/components/CoverThumb";
import { StoreLogo } from "@/components/StoreLogo";
import { listColumnsClass, wideCellClass } from "@/components/WorkRow";
import { storeLabel } from "@/lib/catalogTitle";
import { clerkRequestFailure, requestFromLibrary } from "@/lib/clerk";
import {
  windowEntryFormats,
  windowEntryIsYours,
  windowEntryLibraries,
  windowEntryRequest,
  type WindowEntryView,
  type WindowRequest,
} from "@/lib/join";
import type { TitleTraits } from "@/lib/formats";
import { cn } from "@/lib/utils";

/** Where a request to a library stands. */
type RequestState =
  { kind: "idle" } | { kind: "sending" } | { kind: "sent" } | { kind: "failed"; message: string };

/**
 * Asks the library for a copy of a book it has none of: the library
 * fetches it from a branch, or downloads it on its own store account, as
 * for a request from the person's browser there.
 */
function RequestButton({ ask }: { ask: WindowRequest }) {
  const [state, setState] = useState<RequestState>({ kind: "idle" });
  const send = async () => {
    setState({ kind: "sending" });
    try {
      await requestFromLibrary(ask.libraryId, ask.workId, ask.from);
      setState({ kind: "sent" });
    } catch (err) {
      setState({ kind: "failed", message: clerkRequestFailure(err) });
    }
  };
  if (state.kind === "sent") {
    return (
      <p className="mt-1 text-xs text-ink/70" role="status">
        {ask.from === "library"
          ? `Requested. ${ask.host} is downloading it; it shows here once it's there.`
          : `Requested. It shows with your requests on ${ask.host}.`}
      </p>
    );
  }
  return (
    <div className="mt-1 flex flex-wrap items-center gap-2">
      <Button
        variant="secondary"
        className="h-7 px-2 text-xs"
        disabled={state.kind === "sending"}
        onClick={() => void send()}
      >
        {state.kind === "sending" ? "Requesting…" : "Request"}
      </Button>
      {state.kind === "failed" ? (
        <span className="text-xs text-ink/70" role="alert">
          {state.message}
        </span>
      ) : null}
    </div>
  );
}

/** What the list and the covers both say of a book only other libraries hold. */
function remoteWork(entry: WindowEntryView) {
  const first = entry.editions[0];
  if (!first) return null;
  const ask = windowEntryRequest(entry);
  return {
    first,
    ask,
    series: first.series
      ? `${first.series}${first.series_index ? ` #${first.series_index}` : ""}`
      : null,
    stores: [...new Set(entry.editions.map((e) => e.store))],
    formats: windowEntryFormats(entry)
      .map((format) => (format === "pdf" ? "PDF" : "Audiobook"))
      .join(", "),
    where:
      ask?.from === "branch"
        ? `On a branch of ${ask.host}`
        : `In ${windowEntryLibraries(entry).join(", ")}`,
    yours: windowEntryIsYours(entry),
  };
}

/**
 * One row of the Library's list for a book only other libraries hold, laid
 * out like a work's row: where it is (in place of an acquire state),
 * marked Yours when it is on the person's own store accounts there, with
 * a Request button when no library holding it has a copy yet (it is on a
 * store account there, or only its branches hold it).
 *
 * @param props - The book, and what the list has columns for.
 */
export function RemoteWorkRow({ entry, traits }: { entry: WindowEntryView; traits: TitleTraits }) {
  const book = remoteWork(entry);
  if (!book) return null;
  const { first, ask, series, stores, formats, where, yours } = book;
  return (
    <div className={cn(listColumnsClass, "border-b border-ink/10 px-2 py-2")}>
      <CoverThumb className="h-13 w-13 bg-fold @4xl:h-12 @4xl:w-12" />
      <div className="col-span-2 min-w-0 @4xl:col-span-1">
        <h2 className="truncate font-semibold leading-snug text-ink">{first.title}</h2>
        {first.authors ? <p className="truncate text-sm text-ink/70">{first.authors}</p> : null}
        <p className="truncate text-xs text-ink/70 empty:hidden @4xl:hidden">
          {[
            first.narrators ? `narr. ${first.narrators}` : null,
            series,
            formats,
            ...stores.map(storeLabel),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
        <p className="flex flex-wrap items-center gap-1.5 text-sm text-ink/75 @4xl:hidden">
          {where}
          {yours ? <Badge className="bg-ink text-paper">Yours</Badge> : null}
        </p>
        {ask ? <RequestButton key={`${ask.libraryId}/${ask.workId}`} ask={ask} /> : null}
      </div>
      {traits.narrated ? <span className={wideCellClass}>{first.narrators}</span> : null}
      {traits.inSeries ? <span className={wideCellClass}>{series}</span> : null}
      {traits.narrated ? <span className={wideCellClass} /> : null}
      <span className={wideCellClass}>{formats}</span>
      <span className={wideCellClass}>
        {stores.map((store) => (
          <span key={store} className="flex items-center gap-1.5">
            <StoreLogo source={store} className="h-4 w-4" />
            <span className="truncate">{storeLabel(store)}</span>
          </span>
        ))}
      </span>
      <span className="col-span-2 hidden flex-wrap items-center gap-1.5 text-sm text-ink/75 @4xl:flex">
        {where}
        {yours ? <Badge className="bg-ink text-paper">Yours</Badge> : null}
      </span>
    </div>
  );
}

/**
 * The same book as a cover, for the Library's cover grid.
 *
 * @param props - The book.
 */
export function RemoteWorkTile({ entry }: { entry: WindowEntryView }) {
  const book = remoteWork(entry);
  if (!book) return null;
  const { first, ask, where, yours } = book;
  return (
    <div className="min-w-0">
      <div className="relative aspect-square overflow-hidden rounded-lg bg-fold shadow-sm">
        <CoverThumb className="h-full w-full rounded-none bg-transparent shadow-none" />
        {yours ? <Badge className="absolute bottom-2 left-2 bg-ink text-paper">Yours</Badge> : null}
      </div>
      <h3
        className="mt-2 line-clamp-2 break-words font-semibold leading-snug text-ink"
        title={first.title}
      >
        {first.title}
      </h3>
      {first.authors ? <p className="truncate text-sm text-ink/70">{first.authors}</p> : null}
      <p className="truncate text-sm text-ink/70" title={where}>
        {where}
      </p>
      {ask ? <RequestButton key={`${ask.libraryId}/${ask.workId}`} ask={ask} /> : null}
    </div>
  );
}

/**
 * The line under a work of this library that other libraries hold too:
 * which ones, and Yours when it is on the person's own store accounts in
 * one of them.
 */
export function ElsewhereNote({ entries }: { entries: WindowEntryView[] }) {
  const hosts = [...new Set(entries.flatMap(windowEntryLibraries))];
  if (hosts.length === 0) return null;
  return (
    <p className="mt-0.5 flex flex-wrap items-center gap-1.5 text-xs text-ink/70">
      <span>Also in {hosts.join(", ")}</span>
      {entries.some(windowEntryIsYours) ? (
        <Badge className="bg-ink text-paper">Yours there</Badge>
      ) : null}
    </p>
  );
}
